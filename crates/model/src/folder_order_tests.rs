// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The order the owner puts an account's folders in (#1514): among the folders that share a
//! parent, kept on this computer, with Inbox, Drafts, Sent Items and Deleted Items leading until
//! they are put elsewhere.

use crate::*;

fn listed(mb: &Mailbox, account: Id, parent: Option<Id>) -> Vec<String> {
    let mut v: Vec<&Folder> = mb.folders.iter().filter(|f| f.account == account && f.parent == parent).collect();
    sort_as_listed(&mut v, parent.is_none());
    v.into_iter().map(|f| f.name.clone()).collect()
}

/// An account with Projects and Clients at its top level, and A and B under Projects.
fn mailbox() -> (Mailbox, Id, [Id; 4]) {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "a@example.org");
    let account = mb.accounts[0].id;
    let projects = mb.add_folder(account, None, "Projects").unwrap();
    let clients = mb.add_folder(account, None, "Clients").unwrap();
    let a = mb.add_folder(account, Some(projects), "A").unwrap();
    let b = mb.add_folder(account, Some(projects), "B").unwrap();
    (mb, account, [projects, clients, a, b])
}

const LEAD: [&str; 4] = ["Inbox", "Drafts", "Sent Items", "Deleted Items"];

/// Until the owner moves one the pane is as it always was, and nothing is written of an order.
#[test]
fn folders_are_listed_by_name_until_one_is_moved() {
    let (mb, account, _) = mailbox();
    let mut want: Vec<&str> = LEAD.to_vec();
    want.extend(["Archive", "Clients", "Junk Email", "Outbox", "Projects"]);
    assert_eq!(listed(&mb, account, None), want);
    let file = serde_json::to_string(&mb).unwrap();
    assert!(!file.contains("\"place\"") && !file.contains("favoritePlace"));
    // A file from before (no places) reads the same.
    let read: Mailbox = serde_json::from_str(&file).unwrap();
    assert_eq!(listed(&read, account, None), want);
}

/// Projects goes before Archive, then last; the four that lead stay where they are; a subfolder moves among its
/// siblings only; the order survives the file.
#[test]
fn a_folder_moved_stays_where_it_was_put() {
    let (mut mb, account, [projects, clients, a, b]) = mailbox();
    let archive = mb.folder_of_kind(account, FolderKind::Archive).unwrap();
    assert_eq!(mb.reorder_folder(projects, Some(archive)), Ok(true));
    let mut want: Vec<&str> = LEAD.to_vec();
    want.extend(["Projects", "Archive", "Clients", "Junk Email", "Outbox"]);
    assert_eq!(listed(&mb, account, None), want);
    // `children` follows it too, after the standard folders it ranks.
    let custom: Vec<&str> = mb.children(account, None).iter().filter(|f| f.kind == FolderKind::Custom).map(|f| f.name.as_str()).collect();
    assert_eq!(custom, ["Projects", "Clients"]);
    assert_eq!(mb.reorder_folder(projects, None), Ok(true));
    assert_eq!(listed(&mb, account, None).last().map(String::as_str), Some("Projects"));
    assert_eq!(mb.reorder_folder(projects, None), Ok(false), "last already");
    assert_eq!(mb.reorder_folder(b, Some(a)), Ok(true));
    assert_eq!(listed(&mb, account, Some(projects)), ["B", "A"]);
    // A new folder goes among those placed by its name (#1960).
    mb.add_folder(account, Some(projects), "0 first by name").unwrap();
    assert_eq!(listed(&mb, account, Some(projects)), ["0 first by name", "B", "A"]);
    let read: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    assert_eq!(listed(&read, account, Some(projects)), ["0 first by name", "B", "A"]);
    // Moved under another parent, it loses its old place and goes there by its name too.
    mb.move_folder(clients, Some(projects)).unwrap();
    assert_eq!(listed(&mb, account, Some(projects)), ["0 first by name", "B", "A", "Clients"]);
}

/// What can't be moved is refused, and a refusal changes nothing.
#[test]
fn what_cant_be_moved_is_refused() {
    let (mut mb, account, [projects, clients, a, _]) = mailbox();
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let was = mb.folders.clone();
    for (id, before) in [
        (inbox, Some(inbox)),
        (inbox, Some(a)),
        (projects, Some(projects)),
        (projects, Some(a)),
        (a, Some(clients)),
        (999_999, None),
        (projects, Some(999_999)),
    ] {
        assert!(mb.reorder_folder(id, before).is_err(), "{id} before {before:?}");
    }
    assert_eq!(mb.folders, was);
    // A subfolder of the Inbox doesn't lead: it moves.
    let sub = mb.add_folder(account, Some(inbox), "Sub").unwrap();
    let other = mb.add_folder(account, Some(inbox), "Other").unwrap();
    assert_eq!(mb.reorder_folder(sub, Some(other)), Ok(true));
}

/// A place that isn't a number in a file is passed over, as a file from before.
#[test]
fn a_bad_place_in_a_file_is_passed_over() {
    let (mb, account, [projects, ..]) = mailbox();
    let mut file: serde_json::Value = serde_json::to_value(&mb).unwrap();
    for f in file["folders"].as_array_mut().unwrap() {
        f["place"] = serde_json::json!("first");
        f["favoritePlace"] = serde_json::json!(-1);
    }
    let read: Mailbox = serde_json::from_value(file).unwrap();
    assert!(read.folders.iter().all(|f| f.place.is_none() && f.favorite_place.is_none()));
    assert_eq!(listed(&read, account, Some(projects)), ["A", "B"]);
}

/// A folder deleted into Deleted Items goes last there, whatever place it had, and is no longer
/// a favourite in any place; `children` lists as the pane does.
#[test]
fn a_deleted_folder_goes_last_and_leaves_the_favorites() {
    let (mut mb, account, [projects, clients, ..]) = mailbox();
    assert_eq!(mb.reorder_folder(clients, Some(projects)), Ok(true));
    assert!(mb.folder(clients).unwrap().place.is_some());
    mb.folder_mut(clients).unwrap().favorite = true;
    mb.folder_mut(clients).unwrap().favorite_place = Some(0);
    let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    mb.add_folder(account, Some(deleted), "Aaa").unwrap();
    assert_eq!(mb.delete_folder(clients), Ok(false));
    let f = mb.folder(clients).unwrap();
    assert_eq!((f.parent, f.place, f.favorite, f.favorite_place), (Some(deleted), None, false, None));
    assert_eq!(listed(&mb, account, Some(deleted)), ["Aaa", "Clients"]);
    // A standard folder moved by the owner shows its place in `children` as in the pane.
    let archive = mb.folder_of_kind(account, FolderKind::Archive).unwrap();
    assert_eq!(mb.reorder_folder(archive, None), Ok(true));
    let names: Vec<&str> = mb.children(account, None).iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names.last(), Some(&"Archive"));
}

/// A folder the server lists after the owner has moved one, such as a new Gmail label that holds
/// no mail yet, goes among the placed folders by its name, before the first whose name comes
/// after its own: where the folder menus list it, not at the end of a long list where it looks
/// missing (#1960). The owner's order of the others stays, and moving the new one places it.
#[test]
fn a_folder_added_after_a_move_goes_among_the_placed_by_name() {
    let (mut mb, account, [projects, ..]) = mailbox();
    let archive = mb.folder_of_kind(account, FolderKind::Archive).unwrap();
    assert_eq!(mb.reorder_folder(projects, Some(archive)), Ok(true));
    let budget = mb.add_folder(account, None, "budget").unwrap();
    mb.add_folder(account, None, "Zebra").unwrap();
    assert!(mb.folder(budget).unwrap().place.is_none());
    let mut want: Vec<&str> = LEAD.to_vec();
    want.extend(["budget", "Projects", "Archive", "Clients", "Junk Email", "Outbox", "Zebra"]);
    assert_eq!(listed(&mb, account, None), want);
    let children: Vec<&str> = mb.children(account, None).iter().map(|f| f.name.as_str()).collect();
    assert_eq!(children, want);
    // Moved, it takes a place like the rest, and the pane keeps it there.
    assert_eq!(mb.reorder_folder(budget, None), Ok(true));
    let mut want: Vec<&str> = LEAD.to_vec();
    want.extend(["Projects", "Archive", "Clients", "Junk Email", "Outbox", "Zebra", "budget"]);
    assert_eq!(listed(&mb, account, None), want);
    assert!(mb.folders.iter().filter(|f| f.account == account && f.parent.is_none() && !leads(f)).all(|f| f.place.is_some()));
}

/// Any folder goes anywhere in an account's list, Inbox, Drafts, Sent Items and Deleted Items
/// too: Projects above the Inbox and Deleted Items last. The file keeps it, and the four back at
/// the head in their own order leave no trace in it.
#[test]
fn the_folders_that_lead_move_too() {
    let (mut mb, account, [projects, ..]) = mailbox();
    let of = |mb: &Mailbox, kind| mb.folder_of_kind(account, kind).unwrap();
    let (inbox, drafts, sent, deleted) =
        (of(&mb, FolderKind::Inbox), of(&mb, FolderKind::Drafts), of(&mb, FolderKind::Sent), of(&mb, FolderKind::Deleted));
    assert_eq!(mb.reorder_folder(projects, Some(inbox)), Ok(true));
    let rest = ["Archive", "Clients", "Junk Email", "Outbox"];
    assert_eq!(listed(&mb, account, None), [&["Projects"], &LEAD[..], &rest[..]].concat());
    assert_eq!(mb.reorder_folder(deleted, None), Ok(true));
    assert_eq!(mb.reorder_folder(deleted, None), Ok(false), "last already");
    assert_eq!(mb.reorder_folder(sent, Some(drafts)), Ok(true));
    let want = [&["Projects", "Inbox", "Sent Items", "Drafts"], &rest[..], &["Deleted Items"]].concat();
    assert_eq!(listed(&mb, account, None), want);
    assert_eq!(mb.children(account, None).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), want);
    let mut read: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    assert_eq!(listed(&read, account, None), want);
    // A folder made since goes by its name among the others under the Inbox: never above the
    // Inbox by it, nor under the Deleted Items put last.
    read.add_folder(account, None, "Aardvark").unwrap();
    read.add_folder(account, None, "Zebra").unwrap();
    let want = [&["Projects", "Inbox", "Sent Items", "Drafts", "Aardvark"], &rest[..], &["Zebra", "Deleted Items"]].concat();
    assert_eq!(listed(&read, account, None), want);
    // Back as they were: the four have no place again.
    for (id, before) in [(projects, None), (deleted, Some(of(&mb, FolderKind::Archive))), (drafts, Some(sent))] {
        assert_eq!(mb.reorder_folder(id, before), Ok(true));
    }
    assert_eq!(listed(&mb, account, None), [&LEAD[..], &rest[..], &["Projects"]].concat());
    assert!([inbox, drafts, sent, deleted].iter().all(|id| mb.folder(*id).unwrap().place.is_none()));
}

/// With the Inbox first and a folder among the four, a new one never goes above the Inbox.
#[test]
fn a_new_folder_never_goes_above_the_inbox_by_its_name() {
    let (mut mb, account, [_, clients, ..]) = mailbox();
    let drafts = mb.folder_of_kind(account, FolderKind::Drafts).unwrap();
    assert_eq!(mb.reorder_folder(clients, Some(drafts)), Ok(true));
    mb.add_folder(account, None, "Aardvark").unwrap();
    assert_eq!(listed(&mb, account, None)[..4], ["Inbox", "Aardvark", "Clients", "Drafts"]);
}

/// An older version keeps the four at the head and numbers the others from 0 among themselves:
/// the order it writes is read here with the four where they were put.
#[test]
fn an_order_changed_by_an_older_version_keeps_the_ones_that_lead_where_they_were_put() {
    let (mut mb, account, [projects, clients, ..]) = mailbox();
    let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    assert_eq!(mb.reorder_folder(deleted, None), Ok(true));
    let others: Vec<Id> = mb.children(account, None).iter().filter(|f| !leads(f)).map(|f| f.id).collect();
    let places: Vec<Option<u32>> = others.iter().map(|id| mb.folder(*id).unwrap().place).collect();
    assert_eq!(places, (0..others.len()).map(|n| Some(n as u32)).collect::<Vec<_>>());
    // What the older version does with Projects put before Clients: the others alone, renumbered.
    let mut order: Vec<Id> = others.into_iter().filter(|id| *id != projects).collect();
    let at = order.iter().position(|id| *id == clients).unwrap();
    order.insert(at, projects);
    for (n, id) in order.iter().enumerate() {
        mb.folder_mut(*id).unwrap().place = Some(n as u32);
    }
    let want = ["Inbox", "Drafts", "Sent Items", "Archive", "Projects", "Clients", "Junk Email", "Outbox", "Deleted Items"];
    assert_eq!(listed(&mb, account, None), want);
}

/// One of the four without a place, its kind learned from the server after the owner put the
/// list in order, goes after the one that leads before it.
#[test]
fn a_leading_folder_without_a_place_follows_the_one_before_it() {
    let (mut mb, account, [projects, ..]) = mailbox();
    let (inbox, sent) = (mb.folder_of_kind(account, FolderKind::Inbox).unwrap(), mb.folder_of_kind(account, FolderKind::Sent).unwrap());
    assert_eq!(mb.reorder_folder(projects, Some(inbox)), Ok(true));
    mb.folder_mut(sent).unwrap().place = None;
    assert_eq!(listed(&mb, account, None)[..5], ["Projects", "Inbox", "Drafts", "Sent Items", "Deleted Items"]);
}

/// A refused move puts a folder back at its rank among the others, with the four left where the
/// owner put them meanwhile (#1960).
#[test]
fn a_folder_put_back_leaves_the_ones_that_lead_where_they_are() {
    let (mut mb, account, [projects, clients, ..]) = mailbox();
    let of = |mb: &Mailbox, kind| mb.folder_of_kind(account, kind).unwrap();
    let (inbox, deleted, archive) = (of(&mb, FolderKind::Inbox), of(&mb, FolderKind::Deleted), of(&mb, FolderKind::Archive));
    assert_eq!(mb.reorder_folder(projects, Some(clients)), Ok(true));
    let place = mb.folder(projects).unwrap().place;
    mb.move_folder(projects, Some(inbox)).unwrap();
    assert_eq!(mb.reorder_folder(deleted, None), Ok(true));
    assert_eq!(mb.reorder_folder(clients, Some(archive)), Ok(true));
    mb.folder_mut(projects).unwrap().parent = None;
    mb.put_back_in_place(projects, place);
    let want = ["Inbox", "Drafts", "Sent Items", "Clients", "Projects", "Archive", "Junk Email", "Outbox", "Deleted Items"];
    assert_eq!(listed(&mb, account, None), want);
}

/// A file from before `moveWaiting` keeps a move's saved place through a second move (#1960).
#[test]
fn a_saved_place_from_an_older_file_survives_a_second_move() {
    let (mut mb, _, [projects, clients, a, _]) = mailbox();
    let f = mb.folder_mut(a).unwrap();
    (f.place, f.place_before_move, f.move_waiting) = (None, Some(4), false);
    f.set_parent(Some(clients));
    f.set_parent(Some(projects));
    let f = mb.folder(a).unwrap();
    assert_eq!((f.place_before_move, f.move_waiting), (Some(4), true));
}

/// With a folder of the owner's above the Inbox, neither the folder Snooze makes nor one the
/// owner makes goes above it, or above the Inbox, by its name; nor when every folder is up there.
#[test]
fn a_new_folder_stays_under_the_inbox_when_the_owner_has_folders_above_it() {
    let (mut mb, account, [projects, ..]) = mailbox();
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    assert_eq!(mb.reorder_folder(projects, Some(inbox)), Ok(true));
    mb.ensure_snoozed_folder(account, "Old").unwrap();
    mb.add_folder(account, None, "Aardvark").unwrap();
    let names = listed(&mb, account, None);
    assert_eq!(names[..2], ["Projects", "Inbox"], "{names:?}");
    let others: Vec<Id> = mb.children(account, None).iter().filter(|f| !leads(f)).map(|f| f.id).collect();
    for id in others {
        assert!(mb.reorder_folder(id, Some(inbox)).is_ok());
    }
    mb.add_folder(account, None, "Aaa").unwrap();
    let names = listed(&mb, account, None);
    let at = |name: &str| names.iter().position(|n| n == name).unwrap();
    assert!(at("Aaa") > at("Inbox"), "{names:?}");
}
