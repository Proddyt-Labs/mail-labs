// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft account's folder names as they are kept (#454): cleaned as every name is, here and
//! as the server lists them, so a mailbox kept by an earlier version is cleaned when it is opened
//! without the cleaning going up to the server as a rename, and a folder named with characters
//! that show nothing is still one.

use mailcraft_model::Message;
use serde_json::json;

use super::*;

const ACCOUNT_EMAIL: &str = "owner@example.org";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": ACCOUNT_EMAIL, "kind": "microsoft"})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

fn folder(id: &str, name: &str) -> GraphFolder {
    GraphFolder { id: id.into(), name: name.into(), kind: FolderKind::Custom, ..Default::default() }
}

fn take(s: &mut Session, account: Id, folders: Vec<GraphFolder>) {
    let listing = Some(FolderListing { folders, complete: true });
    apply_graph_mail(s, GraphMailResult { account, email: ACCOUNT_EMAIL.into(), listing, ..Default::default() }).unwrap();
}

/// The listing an earlier version kept of `account`'s folders: the names whole.
fn kept_by_an_earlier_version(s: &mut Session, account: Id, names: &[(&str, &str)]) {
    for (id, name) in names {
        let folder = s.mailbox.alloc_id();
        s.mailbox.folders.push(Folder {
            id: folder,
            account,
            name: (*name).into(),
            server: Some(ServerFolder { id: (*id).into(), name: (*name).into(), ..Default::default() }),
            ..Default::default()
        });
    }
}

#[test]
fn a_mailbox_kept_by_an_earlier_version_sends_no_rename_when_it_is_opened() {
    let (mut s, account) = session();
    kept_by_an_earlier_version(&mut s, account, &[("tp", "Team  Projects"), ("zw", "\u{200b}"), ("lb", "Line\u{200f} two")]);
    s.mailbox.repair();
    assert_eq!(graph_mail_request(&s, account).unwrap().changes, []);
    // The server's list, as it says the same names again, changes nothing either.
    take(&mut s, account, vec![folder("tp", "Team  Projects"), folder("zw", "\u{200b}"), folder("lb", "Line\u{200f} two")]);
    assert_eq!(graph_mail_request(&s, account).unwrap().changes, []);
    let name = |id: &str| s.mailbox.folder_by_server(account, id).and_then(|f| s.mailbox.folder(f)).map(|f| f.name.clone());
    assert_eq!((name("tp"), name("zw"), name("lb")), (Some("Team Projects".into()), Some("Folder".into()), Some("Line two".into())));
}

#[test]
fn a_listing_cleans_the_names_and_a_rename_here_still_goes() {
    let (mut s, account) = session();
    take(&mut s, account, vec![folder("tp", "Team\n  Projects"), folder("zw", "\u{200b}\u{3164}")]);
    let tp = s.mailbox.folder_by_server(account, "tp").unwrap();
    let zw = s.mailbox.folder_by_server(account, "zw").unwrap();
    assert_eq!(s.mailbox.folder(tp).map(|f| f.name.as_str()), Some("Team Projects"));
    // A folder of characters that show nothing is one, with its mail: the list is whole with it.
    s.mailbox.add_message(Message { folder: zw, subject: "Kept".into(), ..Default::default() }).unwrap();
    take(&mut s, account, vec![folder("tp", "Team\n  Projects"), folder("zw", "\u{200b}\u{3164}")]);
    assert!(s.mailbox.folder(zw).is_some() && s.mailbox.messages.values().any(|m| m.folder == zw));
    s.run("folder.rename", &json!({"id": tp, "name": "Team\tProjects  2026"})).unwrap();
    assert_eq!(
        graph_mail_request(&s, account).unwrap().changes,
        [FolderChange::Rename { folder: tp, id: "tp".into(), name: "Team Projects 2026".into() }]
    );
}

#[test]
fn a_folder_made_here_is_the_one_the_server_has_by_that_name_not_a_cleaned_one() {
    // The answer to its making was lost, and the server lists it beside `Team  Projects`,
    // listed as `Team Projects` too: it is the one of its own name, whichever comes first.
    let (mut s, account) = session();
    let here = s.mailbox.alloc_id();
    s.mailbox.folders.push(Folder { id: here, account, name: "Team Projects".into(), ..Default::default() });
    let spaced = GraphFolder { name_cleaned: true, ..folder("tp2", "Team Projects") };
    take(&mut s, account, vec![spaced, folder("tp", "Team Projects")]);
    assert_eq!(s.mailbox.folder(here).and_then(|f| f.server.as_ref()).map(|server| server.id.as_str()), Some("tp"));
    assert!(s.mailbox.folder_by_server(account, "tp2").is_some_and(|other| other != here));
}

#[test]
fn a_folder_an_earlier_version_made_here_beside_one_of_its_name_once_cleaned_is_made_apart() {
    // Made while offline as `Team  Projects` beside the server's `Team Projects`, and not on the
    // server yet when this version opens the file: made there as `Team Projects`, it would meet
    // that one and be taken for it, with what was moved into it.
    let (mut s, account) = session();
    kept_by_an_earlier_version(&mut s, account, &[("tp", "Team Projects")]);
    let mut made_here = |name: &str, kind: FolderKind, awaiting_listing: bool| {
        let id = s.mailbox.alloc_id();
        s.mailbox.folders.push(Folder { id, account, name: name.into(), kind, awaiting_listing, ..Default::default() });
        id
    };
    let (spaced, lone) = (made_here("team  projects", FolderKind::Custom, false), made_here("Other  Work", FolderKind::Custom, false));
    // One kept from before the account was switched from IMAP is on the server already, and is
    // found there by its name; a special folder, by what it is: each keeps its name.
    let switched = made_here("Team   Projects", FolderKind::Custom, true);
    let archive = made_here("Team    Projects", FolderKind::Archive, false);
    s.mailbox.repair();
    let name = |id| s.mailbox.folder(id).map(|f| f.name.clone());
    assert_eq!(
        (name(spaced), name(lone), name(switched), name(archive)),
        (Some("team projects (2)".into()), Some("Other Work".into()), Some("Team Projects".into()), Some("Team Projects".into()))
    );
    let tp = s.mailbox.folder_by_server(account, "tp").unwrap();
    assert_eq!(name(tp), Some("Team Projects".into()));
    let mut made: Vec<(Id, String)> = graph_mail_request(&s, account)
        .unwrap()
        .changes
        .into_iter()
        .filter_map(|change| match change {
            FolderChange::Create { folder, name, .. } => Some((folder, name)),
            _ => None,
        })
        .collect();
    // (Only the folders the owner made are looked at here.)
    made.retain(|(folder, _)| *folder != archive);
    made.sort();
    assert_eq!(made, [(spaced, "team projects (2)".to_string()), (lone, "Other Work".to_string())]);
}

#[test]
fn folders_kept_from_before_a_switch_one_name_once_cleaned_take_no_server_folder() {
    // An earlier version kept IMAP's `Team  Projects` and `Team Projects` as they were. Cleaned,
    // they are one name: which of them the server's `Team Projects` is can't be told (#454).
    let (mut s, account) = session();
    let mut kept = |name: &str| {
        let id = s.mailbox.alloc_id();
        s.mailbox.folders.push(Folder { id, account, name: name.into(), awaiting_listing: true, ..Default::default() });
        id
    };
    let (spaced, plain) = (kept("Team  Projects"), kept("Team Projects"));
    s.mailbox.repair();
    take(&mut s, account, vec![folder("tp", "Team Projects")]);
    assert!(s.mailbox.folder_by_server(account, "tp").is_some_and(|tp| tp != spaced && tp != plain));
    assert!(s.mailbox.folder(spaced).is_none() && s.mailbox.folder(plain).is_none());
}

#[test]
fn a_folder_kept_from_before_a_switch_takes_neither_of_two_of_its_name_at_the_top() {
    // One in a folder this account doesn't have is at the top here, beside the server's own of
    // that name once cleaned: which of them a folder kept from before the switch is can't be told
    // either (#454).
    let (mut s, account) = session();
    let kept = s.mailbox.alloc_id();
    s.mailbox.folders.push(Folder { id: kept, account, name: "Reports".into(), awaiting_listing: true, ..Default::default() });
    let elsewhere = GraphFolder { parent: "calendar".into(), name_cleaned: true, ..folder("rs", "Reports") };
    take(&mut s, account, vec![folder("rp", "Reports"), elsewhere]);
    assert!(s.mailbox.folder(kept).is_none());
    assert!(["rp", "rs"].iter().all(|id| s.mailbox.folder_by_server(account, id).is_some_and(|f| f != kept)));
}

#[test]
fn thousands_of_folders_of_one_name_once_cleaned_are_named_apart_at_once() {
    // A file is outside input: one with thousands of folders side by side that are one name
    // once cleaned opens as quickly as any. (Each is "a", fifteen spaces and tabs in a mix of its
    // own, and "b": short, so that the time is the naming's. Told apart by the number of spaces
    // alone, the names were 200 million characters, and cleaning them took longer than the
    // bound in a debug build of the whole suite.)
    let (mut s, account) = session();
    let count = 20_000;
    for n in 0..count {
        let id = s.mailbox.alloc_id();
        let gap: String = (0..15).map(|bit| if n >> bit & 1 == 1 { '\t' } else { ' ' }).collect();
        s.mailbox.folders.push(Folder { id, account, name: format!("a{gap}b"), ..Default::default() });
    }
    let started = std::time::Instant::now();
    s.mailbox.repair();
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    let names: std::collections::HashSet<&str> = s.mailbox.folders.iter().map(|f| f.name.as_str()).filter(|name| name.starts_with("a b")).collect();
    assert_eq!(names.len(), count);
    assert!(names.contains("a b (2)") && names.contains(format!("a b ({count})").as_str()));
}
