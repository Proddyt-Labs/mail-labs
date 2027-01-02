// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Switching a Microsoft account kept in step by IMAP over to Microsoft Graph (R3.7), as the
//! engine does it. (From end to end, against the fake IMAP server and the Graph stand-in:
//! `apps/mailcraft-cli/tests/graph_switch.rs`.)

use mailcraft_model::sync::{FolderListing, GraphFolder, GraphMailResult, RemoteFlags};
use mailcraft_model::{FlagStatus, Pending, Server};
use serde_json::json;

use super::*;
use crate::cmd::graph_mail::{apply_graph_mail, graph_mail_request};

const OWNER: &str = "owner@contoso.example";

/// A directory of the test's own, made empty.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mailcraft-r37-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Ids {
    account: Id,
    local: Id,
    inbox: Id,
    drafts: Id,
    projects: Id,
    old: Id,
    notes: Id,
    on_server: Id,
    server_draft: Id,
    unsent: Id,
    loose: Id,
    in_notes: Id,
    local_message: Id,
}

fn message(folder: Id, subject: &str, uid: u32) -> Message {
    Message {
        folder,
        subject: subject.into(),
        message_id: format!("{}@example.org", subject.to_lowercase().replace(' ', "-")),
        uid,
        synced: (uid != 0).then_some(RemoteFlags { uid, ..Default::default() }),
        ..Default::default()
    }
}

/// A mailbox as 0.2.1 kept it: a local account with a folder of its own, and a Microsoft account
/// on IMAP whose folders the server has (Inbox, Drafts, Projects marked a favourite, Old) beside
/// one that only is here (Notes), with mail the server has, a draft it has, a draft it hasn't and
/// a message it hasn't.
fn mailbox() -> (Session, Ids) {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let local = mb.accounts[0].id;
    let local_folder = mb.add_folder(local, None, "Recipes").unwrap();
    let local_message = mb.add_message(message(local_folder, "Lentil soup", 0)).unwrap();
    let server = |host: &str| Some(Server { host: host.into(), port: 993, ..Default::default() });
    let account = mb.add_account(Account {
        quota: Some(mailcraft_model::Quota { used: 95, limit: 100 }),
        email: OWNER.into(),
        kind: AccountKind::Imap,
        incoming: server("outlook.office365.com"),
        outgoing: server("smtp.office365.com"),
        oauth: Some(mailcraft_model::OAuth::default()),
        ..Default::default()
    });
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let drafts = mb.folder_of_kind(account, FolderKind::Drafts).unwrap();
    for (id, remote) in [(inbox, "INBOX"), (drafts, "Drafts")] {
        let f = mb.folder_mut(id).unwrap();
        (f.remote, f.uid_validity, f.uid_seen) = (remote.into(), 7, 9);
    }
    let projects = mb.add_folder(account, Some(inbox), "Projects").unwrap();
    let old = mb.add_folder(account, None, "Old").unwrap();
    for (id, remote) in [(projects, "INBOX/Projects"), (old, "Old")] {
        let f = mb.folder_mut(id).unwrap();
        (f.remote, f.uid_validity) = (remote.into(), 3);
    }
    mb.folder_mut(projects).unwrap().favorite = true;
    let notes = mb.add_folder(account, Some(inbox), "Notes").unwrap();
    let flagged = Some(RemoteFlags { uid: 5, flagged: true, ..Default::default() });
    let on_server = mb.add_message(Message { flag: FlagStatus::Flagged, synced: flagged, ..message(inbox, "Quarterly figures", 5) }).unwrap();
    let server_draft = mb.add_message(Message { draft: true, ..message(drafts, "Written elsewhere", 7) }).unwrap();
    let unsent = mb.add_message(Message { draft: true, ..message(drafts, "Not sent yet", 0) }).unwrap();
    let loose = mb.add_message(message(inbox, "Brought in by hand", 0)).unwrap();
    let in_notes = mb.add_message(message(notes, "A note", 0)).unwrap();
    let mut s = Session::at(mb, 1_800_000_000, 0);
    s.view.folder = projects;
    (s, Ids { account, local, inbox, drafts, projects, old, notes, on_server, server_draft, unsent, loose, in_notes, local_message })
}

fn answer(s: &mut Session, account: Id, answer: &str) -> Result<Value, CmdError> {
    s.run("account.graphSwitch", &json!({"account": account, "answer": answer}))
}

fn graph_folder(id: &str, parent: &str, name: &str, kind: FolderKind) -> GraphFolder {
    GraphFolder { id: id.into(), parent: parent.into(), name: name.into(), kind, ..Default::default() }
}

fn listed(s: &mut Session, account: Id, folders: Vec<GraphFolder>, complete: bool) {
    let result = GraphMailResult { account, email: OWNER.into(), listing: Some(FolderListing { folders, complete }), ..Default::default() };
    apply_graph_mail(s, result).unwrap();
}

#[test]
fn later_keeps_the_account_on_imap() {
    let (mut s, ids) = mailbox();
    let before = s.mailbox.clone();
    let said = answer(&mut s, ids.account, "later").unwrap();
    assert_eq!(said["later"], json!(true));
    let a = s.mailbox.account(ids.account).unwrap();
    assert_eq!((a.kind, a.graph_switch), (AccountKind::Imap, GraphSwitch::Later));
    // Nothing else is any different, and the answer is kept with the account in the file.
    let mut was = before;
    was.account_mut(ids.account).unwrap().graph_switch = GraphSwitch::Later;
    assert_eq!(s.mailbox, was);
    let written = String::from_utf8(crate::io::write_mailbox(&s.mailbox).unwrap()).unwrap();
    assert!(written.contains(r#""graphSwitch":"later""#), "{written}");
    assert_eq!(crate::io::read_mailbox(written.as_bytes()).unwrap().account(ids.account).unwrap().graph_switch, GraphSwitch::Later);
    // A file that says something else there opens as not asked.
    let odd = written.replace(r#""graphSwitch":"later""#, r#""graphSwitch":{"x":1}"#);
    assert_eq!(crate::io::read_mailbox(odd.as_bytes()).unwrap().account(ids.account).unwrap().graph_switch, GraphSwitch::NotAsked);
}

#[test]
fn only_a_microsoft_account_on_imap_is_asked() {
    let (mut s, ids) = mailbox();
    assert!(answer(&mut s, ids.local, "switch").is_err());
    assert!(s.run("account.graphSwitch", &json!({"account": ids.account, "answer": "maybe"})).is_err());
    assert!(s.run("account.graphSwitch", &json!({"account": 999_999, "answer": "switch"})).is_err());
    let mut plain = Session::empty();
    assert!(matches!(plain.run("account.graphSwitch", &json!({"answer": "switch"})), Err(CmdError::Disabled(_))));
}

#[test]
fn switching_waits_while_anything_waits_for_the_imap_server() {
    let (mut s, ids) = mailbox();
    let dir = scratch("waits");
    s.path = Some(dir.join("mailbox.mailcraft"));
    // A flag changed here that the server hasn't been told, and a deletion it hasn't either.
    s.mailbox.message_mut(ids.on_server).unwrap().flag = FlagStatus::None;
    s.mailbox.pending.push(Pending::Delete {
        account: ids.account,
        from: "INBOX".into(),
        uid: 4,
        message_id: String::new(),
        seen: None,
        original: false,
    });
    let said = answer(&mut s, ids.account, "switch").unwrap();
    assert_eq!((said["switched"].clone(), said["waiting"].clone()), (json!(false), json!(2)));
    // Noted, so that the switch goes ahead once a Send/Receive has told the server; nothing else.
    let a = s.mailbox.account(ids.account).unwrap();
    assert_eq!((a.kind, a.graph_switch), (AccountKind::Imap, GraphSwitch::Switching));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no backup yet");
    // The server took both: the switch goes ahead.
    s.mailbox.message_mut(ids.on_server).unwrap().synced = Some(RemoteFlags { uid: 5, ..Default::default() });
    s.mailbox.message_mut(ids.on_server).unwrap().flag = FlagStatus::None;
    s.mailbox.pending.clear();
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["switched"], json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switching_waits_for_the_original_of_mail_moved_out_until_it_is_gone() {
    let (mut s, ids) = mailbox();
    let dir = scratch("moved-out");
    s.path = Some(dir.join("mailbox.mailcraft"));
    let recipes = s.mailbox.message(ids.local_message).unwrap().folder;
    // Moved to this computer and not saved yet: its original stays on the server until it is,
    // and no Send/Receive could delete it now (#451).
    s.run("mail.move", &json!({"ids": [ids.on_server], "folder": recipes})).unwrap();
    // Beside a move within the account, which can go now.
    s.run("mail.move", &json!({"ids": [ids.server_draft], "folder": ids.old})).unwrap();
    assert_eq!(crate::cmd::account::unpushed(&s, ids.account), 1);
    // One the server can't be told of (its mailbox is no longer followed, or it has no UID
    // there) never holds it up.
    for (from, uid) in [("Gone", 9), ("INBOX", 0)] {
        s.mailbox.pending.push(Pending::Move { account: ids.account, message: ids.local_message, from: from.into(), uid, synced: None, to: recipes });
    }
    let said = answer(&mut s, ids.account, "switch").unwrap();
    assert_eq!((said["switched"].clone(), said["waiting"].clone()), (json!(false), json!(2)));
    assert_eq!(left_behind(&s, ids.account), 2, "switching without them leaves both behind");
    // Saved: the deletion can go now too, and each is counted once.
    s.run("file.save", &json!({})).unwrap();
    assert_eq!((crate::cmd::account::unpushed(&s, ids.account), waiting(&s, ids.account)), (2, 2));
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["waiting"], json!(2));
    // The server did both: the switch goes ahead.
    s.mailbox.pending.clear();
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["switched"], json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switch_without_them_leaves_what_waits_in_the_backup() {
    let (mut s, ids) = mailbox();
    let dir = scratch("without");
    s.path = Some(dir.join("mailbox.mailcraft"));
    // A flag and a deletion the IMAP server can't be told (it is turned off, say).
    s.mailbox.message_mut(ids.on_server).unwrap().flag = FlagStatus::None;
    s.mailbox.pending.push(Pending::Delete {
        account: ids.account,
        from: "INBOX".into(),
        uid: 4,
        message_id: String::new(),
        seen: None,
        original: false,
    });
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["waiting"], json!(2));
    let before = s.mailbox.clone();
    let said = answer(&mut s, ids.account, "switchWithout").unwrap();
    assert_eq!((said["switched"].clone(), said["leftBehind"].clone()), (json!(true), json!(2)));
    // They are in the backup, as they were.
    let backup = crate::io::open_path(&dir.join("mailbox (backup 2027-01-15).mailcraft")).unwrap();
    assert_eq!(backup.message(ids.on_server).map(|m| m.flag), Some(FlagStatus::None));
    assert_eq!(backup.pending, before.pending);
    assert_eq!(s.mailbox.account(ids.account).unwrap().kind, AccountKind::Microsoft);
    assert!(s.mailbox.pending.iter().all(|p| p.account() != ids.account));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mailbox_that_isnt_in_a_file_isnt_switched() {
    let (mut s, ids) = mailbox();
    let before = s.mailbox.clone();
    let refused = answer(&mut s, ids.account, "switch").unwrap_err();
    assert!(refused.to_string().contains("save the mailbox to a file first"), "{refused}");
    assert_eq!(s.mailbox, before);
}

#[test]
fn switching_backs_up_first_and_keeps_what_only_is_here() {
    let (mut s, ids) = mailbox();
    let dir = scratch("switch");
    let path = dir.join("mailbox.mailcraft");
    s.path = Some(path.clone());
    let before = s.mailbox.clone();
    let said = answer(&mut s, ids.account, "switch").unwrap();
    assert_eq!(said["switched"], json!(true));
    // The backup is the whole mailbox as it was, beside the file, with the date in its name.
    let backup = dir.join("mailbox (backup 2027-01-15).mailcraft");
    assert_eq!(said["backup"], json!(backup.to_string_lossy()));
    assert_eq!(crate::io::open_path(&backup).unwrap(), before);
    // A Microsoft account kept in step through Graph, with no mail servers and its sign-in.
    let a = s.mailbox.account(ids.account).unwrap();
    assert_eq!((a.kind, a.incoming.is_none(), a.outgoing.is_none(), a.graph_switch), (AccountKind::Microsoft, true, true, GraphSwitch::NotAsked));
    assert_eq!(a.quota, None);
    assert!(a.oauth.is_some());
    // What the server has is gone here, to come down afresh.
    assert!(s.mailbox.message(ids.on_server).is_none() && s.mailbox.message(ids.server_draft).is_none());
    assert_eq!((said["dropped"].clone(), said["drafts"].clone(), said["kept"].clone()), (json!(2), json!(1), json!(2)));
    // The draft that never went up waits to go up as the server's.
    let draft = s.mailbox.message(ids.unsent).unwrap();
    assert_eq!((draft.account, draft.folder), (ids.account, ids.drafts));
    let sd = draft.server_draft.as_ref().unwrap();
    assert!(sd.pending && !sd.marker.is_empty() && sd.synced.is_none());
    assert_eq!(graph_mail_request(&s, ids.account).unwrap().drafts.len(), 1);
    // The folder that only was here, and the message the server hasn't, are in a local folder.
    let kept = said["keptIn"].as_u64().unwrap();
    let kept_folder = s.mailbox.folder(kept).unwrap();
    assert_eq!((kept_folder.account, kept_folder.name.as_str(), kept_folder.parent), (ids.local, "Kept from owner@contoso.example", None));
    let notes = s.mailbox.folder(ids.notes).unwrap();
    assert_eq!((notes.account, notes.parent), (ids.local, Some(kept)));
    let (in_notes, loose) = (s.mailbox.message(ids.in_notes).unwrap(), s.mailbox.message(ids.loose).unwrap());
    assert_eq!((in_notes.account, in_notes.folder), (ids.local, ids.notes));
    assert_eq!((loose.account, loose.folder), (ids.local, kept));
    // The local account is as it was.
    assert_eq!(s.mailbox.message(ids.local_message), before.message(ids.local_message));
    // The server's folders stay, emptied, waiting for Graph's listing; never made there.
    for id in [ids.inbox, ids.drafts, ids.projects, ids.old] {
        let f = s.mailbox.folder(id).unwrap();
        assert_eq!((f.account, f.remote.as_str(), f.uid_validity, f.uid_seen, f.server.is_none()), (ids.account, "", 0, 0, true));
        assert_eq!(f.awaiting_listing, f.kind == FolderKind::Custom, "{}", f.name);
    }
    assert!(s.mailbox.folder(ids.projects).unwrap().favorite);
    assert!(graph_mail_request(&s, ids.account).unwrap().changes.is_empty());
    assert_eq!(s.view.folder, ids.projects);
    // Nothing goes back to before: what was before is the backup.
    assert!(!s.can_undo());
    let _ = s.run("edit.undo", &json!({}));
    assert_eq!(s.mailbox.account(ids.account).unwrap().kind, AccountKind::Microsoft);
    // Switched again the next day (after going back to the backup), the copy has a name of its own.
    let next = backup_path(&path, "2027-01-15").unwrap();
    assert_eq!(next, dir.join("mailbox (backup 2027-01-15, 2).mailcraft"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn graphs_first_complete_listing_finds_the_folders_by_path() {
    let (mut s, ids) = mailbox();
    let dir = scratch("listing");
    s.path = Some(dir.join("mailbox.mailcraft"));
    answer(&mut s, ids.account, "switch").unwrap();
    let server = vec![
        graph_folder("in", "", "Inbox", FolderKind::Inbox),
        graph_folder("dr", "", "Drafts", FolderKind::Drafts),
        graph_folder("pr", "in", "projects", FolderKind::Custom),
        graph_folder("ab", "", "A/B", FolderKind::Custom),
    ];
    // A listing cut short finds what it has, and removes nothing.
    listed(&mut s, ids.account, server.clone(), false);
    assert!(s.mailbox.folder(ids.old).is_some_and(|f| f.awaiting_listing));
    listed(&mut s, ids.account, server, true);
    // The Inbox by its kind, Projects by its name under it: the same folders, favourite and all.
    let id_of = |s: &Session, id: Id| s.mailbox.folder(id).and_then(|f| f.server.as_ref()).map(|server| server.id.clone());
    assert_eq!((id_of(&s, ids.inbox), id_of(&s, ids.drafts), id_of(&s, ids.projects)), (Some("in".into()), Some("dr".into()), Some("pr".into())));
    let projects = s.mailbox.folder(ids.projects).unwrap();
    assert!(projects.favorite && !projects.awaiting_listing);
    assert_eq!(projects.parent, Some(ids.inbox));
    // What Graph has that IMAP never showed is new; what Graph doesn't have of IMAP's is gone.
    assert!(s.mailbox.folder_by_server(ids.account, "ab").is_some());
    assert!(s.mailbox.folder(ids.old).is_none());
    assert!(s.mailbox.folders.iter().all(|f| !f.awaiting_listing));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn folders_one_name_once_cleaned_are_neither_taken_for_the_other() {
    // IMAP listed `Reports ` and `Reports`, kept here as `Reports` and `Reports (2)` in the order
    // it listed them: which is which on the server can't be told, so neither takes a server
    // folder, its favourite mark with it, whichever Graph lists first (#454). One alone is found
    // by its name, cleaned or not.
    for spaced_first in [false, true] {
        let (mut s, ids) = mailbox();
        let dir = scratch(&format!("alike-{spaced_first}"));
        s.path = Some(dir.join("mailbox.mailcraft"));
        let mut imap = |name: &str, remote: &str| {
            let id = s.mailbox.add_folder(ids.account, None, name).unwrap();
            s.mailbox.folder_mut(id).unwrap().remote = remote.into();
            id
        };
        let (reports, numbered, team) = (imap("Reports", "Reports "), imap("Reports (2)", "Reports"), imap("Team Projects", "Team  Projects"));
        s.mailbox.folder_mut(reports).unwrap().favorite = true;
        answer(&mut s, ids.account, "switch").unwrap();
        let cleaned = |id: &str, name: &str| GraphFolder { name_cleaned: true, ..graph_folder(id, "", name, FolderKind::Custom) };
        let mut server = vec![
            graph_folder("in", "", "Inbox", FolderKind::Inbox),
            graph_folder("dr", "", "Drafts", FolderKind::Drafts),
            graph_folder("rp", "", "Reports", FolderKind::Custom),
            cleaned("rs", "Reports"),
            cleaned("tp", "Team Projects"),
        ];
        if spaced_first {
            server.swap(2, 3);
        }
        listed(&mut s, ids.account, server, true);
        assert!(s.mailbox.folder(reports).is_none() && s.mailbox.folder(numbered).is_none(), "spaced first: {spaced_first}");
        for id in ["rp", "rs"] {
            let found = s.mailbox.folder_by_server(ids.account, id).and_then(|f| s.mailbox.folder(f));
            assert!(found.is_some_and(|f| !f.favorite), "{id}, spaced first: {spaced_first}");
        }
        assert_eq!(s.mailbox.folder_by_server(ids.account, "tp"), Some(team));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn an_unlisted_folder_that_holds_mail_is_kept() {
    let (mut s, ids) = mailbox();
    let dir = scratch("unlisted");
    s.path = Some(dir.join("mailbox.mailcraft"));
    answer(&mut s, ids.account, "switch").unwrap();
    // (Nothing should put mail there; if anything does, it isn't lost.)
    s.mailbox.add_message(message(ids.old, "Somehow here", 0)).unwrap();
    listed(&mut s, ids.account, vec![graph_folder("in", "", "Inbox", FolderKind::Inbox)], true);
    let old = s.mailbox.folder(ids.old).unwrap();
    assert!(!old.awaiting_listing && old.server.is_none());
    assert_eq!(s.mailbox.count(ids.old), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mailbox_without_a_local_account_gets_one_for_what_only_is_here() {
    let (mut s, ids) = mailbox();
    s.mailbox.remove_account(ids.local).unwrap();
    let dir = scratch("nolocal");
    s.path = Some(dir.join("mailbox.mailcraft"));
    let said = answer(&mut s, ids.account, "switch").unwrap();
    let kept = s.mailbox.folder(said["keptIn"].as_u64().unwrap()).unwrap();
    let local = s.mailbox.account(kept.account).unwrap();
    assert_eq!((local.kind, local.name.as_str()), (AccountKind::Local, "On this computer"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_message_whose_draft_went_with_the_switch_counts_as_not_saved() {
    let (mut s, ids) = mailbox();
    s.path = Some(scratch("switch-draft").join("mailbox.mailcraft"));
    s.run("mail.editDraft", &json!({"id": ids.server_draft})).unwrap();
    assert!(s.compose.as_ref().is_some_and(|c| c.draft == Some(ids.server_draft) && !c.dirty));
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["switched"], json!(true));
    assert!(s.mailbox.message(ids.server_draft).is_none());
    // What is written is saved nowhere now (#573): closing it asks, and a save makes a new draft.
    let c = s.compose.as_ref().unwrap();
    assert!(c.draft.is_none() && c.dirty, "{:?}", (c.draft, c.dirty));
    assert_eq!(c.subject, "Written elsewhere");
}

#[test]
fn a_message_put_aside_whose_draft_went_with_the_switch_counts_as_not_saved_too() {
    let (mut s, ids) = mailbox();
    s.path = Some(scratch("switch-draft-aside").join("mailbox.mailcraft"));
    let aside = s.run("mail.editDraft", &json!({"id": ids.server_draft})).unwrap()["compose"].as_u64().unwrap();
    s.run("mail.new", &json!({})).unwrap();
    assert_ne!(s.compose_id(), Some(aside));
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["switched"], json!(true));
    // The one put aside is saved nowhere now as well (#286, #573).
    let c = s.composing_by_id(aside).unwrap();
    assert!(c.draft.is_none() && c.dirty, "{:?}", (c.draft, c.dirty));
    assert_eq!(c.subject, "Written elsewhere");
}

#[test]
fn a_switched_account_has_no_calendar_and_contacts_server_of_its_own() {
    let (mut s, ids) = mailbox();
    const WORK: &str = "https://dav.example.org/cal/work/";
    s.mailbox.account_mut(ids.account).unwrap().dav = Some(mailcraft_model::DavServer {
        calendar_homes: vec!["https://dav.example.org/cal/".into()],
        collections: vec![mailcraft_model::DavCollectionState { href: WORK.into(), ..Default::default() }],
        ..Default::default()
    });
    // What the server gave stays as the mailbox's own, pointing at no server (#2280 review).
    let origin = mailcraft_model::Origin { account: ids.account, id: WORK.into(), ..Default::default() };
    let calendar = s.mailbox.alloc_id();
    s.mailbox.calendars.push(mailcraft_model::Calendar {
        id: calendar,
        name: "Work".into(),
        origin,
        rights: mailcraft_model::Rights::Read,
        ..Default::default()
    });
    let dir = scratch("dav");
    s.path = Some(dir.join("mailbox.mailcraft"));
    s.dav_listed.insert(ids.account, 1);
    s.dav_asked.insert(ids.account, (1, 1));
    s.dav_seen.insert(ids.account, Default::default());
    assert_eq!(answer(&mut s, ids.account, "switch").unwrap()["switched"], json!(true));
    assert!(s.mailbox.account(ids.account).unwrap().dav.is_none());
    // What was known of the server goes too, and a read under way is not taken in (#2419).
    assert_eq!(s.dav_generation.get(&ids.account).copied(), Some(1));
    assert!(!s.dav_listed.contains_key(&ids.account) && !s.dav_asked.contains_key(&ids.account) && !s.dav_seen.contains_key(&ids.account));
    assert!(s.mailbox.calendars.iter().find(|c| c.id == calendar).is_some_and(|c| c.origin.is_local() && c.rights.can_edit()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `Kept from` folder whose name differs only in non-ASCII case is the same folder to the
/// mailbox, so it is used again rather than refused as taken (#747).
#[test]
fn a_kept_folder_named_alike_in_unicode_case_is_used_again() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let local = mb.local_account();
    let there = mb.add_folder(local, None, "Kept from ada@BÜCHER.example").unwrap();
    let of = Account { email: "ada@bücher.example".into(), ..Default::default() };
    assert_eq!(kept_folder_again(&mut mb, &of).unwrap().folder, there);
    let next = kept_folder(&mut mb, &of).unwrap().folder;
    assert_eq!(mb.folder(next).unwrap().name, "Kept from ada@bücher.example (2)");
}

/// The account of [`mailbox`] with two messages snoozed until an hour from now, which its server has
/// in Snoozed, and one there that only this computer has. The account, the Inbox, and the messages.
fn snoozed_on_imap(name: &str) -> (Session, Id, Id, [Id; 3], std::path::PathBuf) {
    let (mut s, ids) = mailbox();
    let dir = scratch(name);
    s.path = Some(dir.join("mailbox.mailcraft"));
    let second = s.mailbox.add_message(message(ids.inbox, "Second", 6)).unwrap();
    let all = [ids.on_server, second, ids.loose];
    s.run("mail.snooze", &json!({"ids": all, "until": s.now() + 3_600})).unwrap();
    let snoozed = s.mailbox.snoozed_folder(ids.account).unwrap();
    s.mailbox.pending.clear();
    let f = s.mailbox.folder_mut(snoozed).unwrap();
    (f.remote, f.uid_validity) = ("Snoozed".into(), 5);
    for (uid, id) in [(1, ids.on_server), (2, second)] {
        let m = s.mailbox.message_mut(id).unwrap();
        (m.uid, m.flag, m.synced) = (uid, FlagStatus::None, Some(RemoteFlags { uid, ..Default::default() }));
    }
    (s, ids.account, ids.inbox, all, dir)
}

/// Graph lists the folders, and in Snoozed the two messages, under ids of its own.
fn snoozed_comes_down(s: &mut Session, account: Id) {
    let there = |id: &str, subject: &str| mailcraft_model::sync::GraphMessage {
        server: mailcraft_model::sync::ServerMessage { id: id.into(), folder: "sn".into(), ..Default::default() },
        message_id: message(0, subject, 0).message_id,
        subject: subject.into(),
        ..Default::default()
    };
    listed(s, account, vec![graph_folder("in", "", "Inbox", FolderKind::Inbox), graph_folder("sn", "", "Snoozed", FolderKind::Custom)], true);
    let page = mailcraft_model::sync::MessagePage {
        folder: "sn".into(),
        messages: vec![there("Q", "Quarterly figures"), there("S", "Second")],
        link: "D".into(),
        caught_up: true,
        ..Default::default()
    };
    apply_graph_mail(s, GraphMailResult { account, email: OWNER.into(), pages: vec![page], whole: true, ..Default::default() }).unwrap();
}

fn of_account<'a>(s: &'a Session, account: Id, subject: &str) -> &'a Message {
    let found: Vec<_> = s.mailbox.messages.values().filter(|m| m.account == account && m.subject == subject).collect();
    assert_eq!(found.len(), 1, "{subject}");
    found[0]
}

#[test]
fn snoozed_mail_waits_on_through_the_switch_and_comes_back_at_its_time() {
    for how in ["switch", "switchWithout"] {
        let (mut s, account, inbox, [.., loose], dir) = snoozed_on_imap(&format!("snoozed-{how}"));
        let until = s.now() + 3_600;
        assert_eq!(answer(&mut s, account, how).unwrap()["switched"], json!(true), "{how}");
        // What only is here lies in a folder on this computer now, whose mail nothing would bring
        // back from there: it is back.
        let here = s.mailbox.message(loose).unwrap();
        assert!(here.came_back() && here.account != account, "{:?}", here.snooze);
        // (The mailbox may be closed before its mail has come down.)
        let kept = crate::io::write_mailbox(&s.mailbox).unwrap();
        s.mailbox = crate::io::read_mailbox(&kept).unwrap();
        snoozed_comes_down(&mut s, account);
        let snoozed = s.mailbox.snoozed_folder(account).unwrap();
        for subject in ["Quarterly figures", "Second"] {
            let m = of_account(&s, account, subject);
            assert!(m.folder == snoozed && m.snooze.is_some_and(|z| z.waiting() && z.until == until), "{how}: {subject}: {:?}", m.snooze);
        }
        s.clock.now = Some(until);
        assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"].as_array().unwrap().len(), 2, "{how}");
        assert_eq!(of_account(&s, account, "Second").folder, inbox);
        assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_return_the_imap_server_never_heard_of_is_made_after_a_switch_without() {
    let (mut s, account, inbox, [_, second, _], dir) = snoozed_on_imap("snoozed-returning");
    s.run("mail.unsnooze", &json!({"ids": [second]})).unwrap();
    assert_eq!(answer(&mut s, account, "switchWithout").unwrap()["switched"], json!(true));
    snoozed_comes_down(&mut s, account);
    s.run("mail.returnDue", &json!({})).unwrap();
    assert_eq!(of_account(&s, account, "Second").folder, inbox, "it was asked back before the switch");
    assert_ne!(of_account(&s, account, "Quarterly figures").folder, inbox);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An IMAP run's answer that comes in after the account changed under it: a listing with Projects,
/// and a message that is new in the Inbox.
fn late(s: &Session, ids: &Ids) -> mailcraft_model::sync::SyncResult {
    use mailcraft_model::sync::{FolderDelta, ListedFolder};
    let listed = |remote: &str, name: &str, kind| ListedFolder { remote: remote.into(), name: name.into(), kind, ..Default::default() };
    mailcraft_model::sync::SyncResult {
        account: ids.account,
        email: OWNER.into(),
        server: s.mailbox.account(ids.account).unwrap().sign_in_server(false),
        listed: vec![listed("INBOX", "Inbox", FolderKind::Inbox), listed("Projects", "Projects", FolderKind::Custom)],
        folders: vec![FolderDelta {
            remote: "INBOX".into(),
            kind: FolderKind::Inbox,
            uid_validity: 7,
            uid_seen: 12,
            new: vec![message(0, "Late news", 12)],
            ..Default::default()
        }],
        partial: true,
        ..Default::default()
    }
}

/// A message in the Outbox of `account`, marked as being sent, as a run that took it along left it.
fn being_sent(s: &mut Session, account: Id, subject: &str) -> Id {
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("", "kit@example.org")];
    let id = s.mailbox.add_message(Message { to, ..message(outbox, subject, 0) }).unwrap();
    s.send_marking(account, &[id]).unwrap();
    id
}

/// The late answer `result` was left out, but for what it says was sent: nobody is asked to look for
/// `sent`, and `waits`, which didn't go, goes with the next run.
fn only_the_sent_is_taken(s: &mut Session, ids: &Ids, mut result: mailcraft_model::sync::SyncResult) {
    use crate::cmd::account::{SyncTotals, apply_sync_part};
    let (sent, waits) = (being_sent(s, ids.account, "Went"), being_sent(s, ids.account, "Waits"));
    result.sent = vec![sent];
    let folders = s.mailbox.folders.clone();
    let mut run = SyncTotals::default();
    let said = apply_sync_part(s, &mut run, result.clone()).unwrap();
    assert_eq!((said["new"].as_u64(), said["sent"].as_u64()), (Some(0), Some(1)));
    assert!(said["said"][0].as_str().unwrap().contains("was changed while its Send/Receive was under way"), "{said}");
    // The rest of the run too, and the owner is told once.
    (result.sent, result.partial) = (Vec::new(), false);
    apply_sync_part(s, &mut run, result).unwrap();
    assert_eq!((run.errors.len(), run.new, run.sent), (1, 0, 1), "{:?}", run.errors);
    assert!(run.failed());
    s.send_run_answered(ids.account);
    assert!(s.mailbox.folders == folders, "no folder is made or tied to the old server");
    assert!(!s.mailbox.messages.values().any(|m| m.subject == "Late news"));
    let in_sent = s.mailbox.folder_of_kind(ids.account, FolderKind::Sent);
    assert_eq!(s.mailbox.message(sent).map(|m| m.folder), in_sent, "neither sent again nor held");
    assert_eq!(s.send_hold_unanswered(ids.account), None);
    assert!(s.mailbox.message(waits).is_some_and(|m| m.held.is_empty() && Some(m.folder) != in_sent));
}

/// What an IMAP run still brings after the account went over to Graph isn't the account's any more:
/// Graph brings the same mail, which would be here twice, and the folders are made again there.
#[test]
fn a_late_imap_answer_is_not_taken_into_a_switched_account() {
    let (mut s, ids) = mailbox();
    let result = late(&s, &ids);
    switch(&mut s, ids.account).unwrap();
    only_the_sent_is_taken(&mut s, &ids, result);
    assert!(!s.mailbox.folders.iter().any(|f| f.name.contains("(2)")));
    let asked = graph_mail_request(&s, ids.account).unwrap();
    assert!(asked.changes.is_empty(), "{:?}", asked.changes);
    // What was sent through Graph names no server, and is filed as ever.
    let sent = being_sent(&mut s, ids.account, "Through Graph");
    let result = mailcraft_model::sync::SyncResult { account: ids.account, sent: vec![sent], filed: vec![sent], ..Default::default() };
    crate::cmd::account::apply_sync(&mut s, result).unwrap();
    assert_eq!(s.mailbox.message(sent).map(|m| m.folder), s.mailbox.folder_of_kind(ids.account, FolderKind::Sent));
}

/// The same when the owner gave the account another server, or name to sign in with, under a run.
#[test]
fn a_late_answer_of_the_server_the_account_had_is_not_taken_in() {
    for edit in [json!({"incoming": {"host": "imap.other.example"}}), json!({"username": "grace"})] {
        let (mut s, ids) = mailbox();
        s.mailbox.account_mut(ids.account).unwrap().oauth = None;
        let result = late(&s, &ids);
        let mut params = edit.clone();
        params["id"] = json!(ids.account);
        s.run("account.edit", &params).unwrap();
        only_the_sent_is_taken(&mut s, &ids, result);
        // One of the server it has now is.
        let result = late(&s, &ids);
        crate::cmd::account::apply_sync(&mut s, result).unwrap();
        assert_eq!(s.mailbox.messages.values().filter(|m| m.subject == "Late news").count(), 1, "{edit}");
    }
}

/// Every kind of news in one late answer: what the run sent, what was refused and what it deleted on
/// the server is known, so nothing is deleted by number again; what it moved isn't, so that waits, and
/// the next run settles it with each message here once.
#[test]
fn what_a_late_answer_moved_deleted_and_refused_is_settled_by_the_next_run() {
    use crate::cmd::account::{apply_sync, sync_request};
    use mailcraft_model::sync::{Deleted, FolderDelta, Moved, RemoteOp, SyncResult};
    let (mut s, ids) = mailbox();
    s.mailbox.account_mut(ids.account).unwrap().oauth = None;
    let goes = s.mailbox.add_message(message(ids.inbox, "Old news", 6)).unwrap();
    s.run("mail.move", &json!({"ids": [ids.on_server], "folder": ids.projects})).unwrap();
    s.run("mail.deletePermanently", &json!({"ids": [goes]})).unwrap();
    // The original of a message an earlier run could only copy.
    let original = Pending::Delete { account: ids.account, from: "INBOX".into(), uid: 7, message_id: String::new(), seen: None, original: true };
    s.mailbox.pending.push(original);
    let (sent, refused) = (being_sent(&mut s, ids.account, "Went"), being_sent(&mut s, ids.account, "Turned away"));
    let moved = Moved { message: ids.on_server, from: "INBOX".into(), uid: 5, to_folder: ids.projects, ..Default::default() };
    let result = SyncResult {
        moved: vec![Moved { new_uid: 30, uid_validity: 3, ..moved.clone() }],
        deleted: vec![Deleted { from: "INBOX".into(), uid: 6 }],
        originals_gone: vec![Deleted { from: "INBOX".into(), uid: 7 }],
        sent: vec![sent],
        filed: vec![sent],
        refused: vec![(refused, "550 no such user".into())],
        partial: false,
        ..late(&s, &ids)
    };
    s.run("account.edit", &json!({"id": ids.account, "username": "grace"})).unwrap();
    apply_sync(&mut s, result).unwrap();
    s.send_run_answered(ids.account);
    let in_sent = s.mailbox.folder_of_kind(ids.account, FolderKind::Sent);
    assert_eq!(s.mailbox.message(sent).map(|m| m.folder), in_sent);
    assert!(!s.mailbox.message(refused).unwrap().held.is_empty(), "held, and its owner sees why");
    assert_eq!(s.send_hold_unanswered(ids.account), None);
    // The next run is asked for the move again, and sends and deletes nothing twice.
    let request = sync_request(&s, ids.account).unwrap();
    assert!(request.outbox.is_empty());
    assert!(request.ops.iter().any(|op| matches!(op, RemoteOp::Move { uid: 5, .. })), "{:?}", request.ops);
    assert!(!request.ops.iter().any(|op| matches!(op, RemoteOp::Delete { .. })), "{:?}", request.ops);
    // It finds it done, and the message where the first run put it.
    let copy = message(0, "Quarterly figures", 30);
    let projects =
        FolderDelta { id: Some(ids.projects), remote: "INBOX/Projects".into(), uid_validity: 3, uid_seen: 30, new: vec![copy], ..Default::default() };
    let next = SyncResult {
        account: ids.account,
        email: OWNER.into(),
        server: s.mailbox.account(ids.account).unwrap().sign_in_server(false),
        moved: vec![Moved { gone: true, ..moved }],
        folders: vec![projects],
        ..Default::default()
    };
    apply_sync(&mut s, next).unwrap();
    let here: Vec<_> = s.mailbox.messages.values().filter(|m| m.subject == "Quarterly figures").map(|m| (m.id, m.folder, m.uid)).collect();
    assert_eq!(here, [(ids.on_server, ids.projects, 30)]);
    assert!(s.mailbox.message(goes).is_none() && s.mailbox.pending.is_empty(), "{:?}", s.mailbox.pending);
}
