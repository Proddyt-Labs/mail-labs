// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder on screen of an Exchange server account (Q15): a light look reads the Inbox and
//! that folder, a run of every folder names it to be read right after the Inbox, and a light look
//! leaves alone what a whole run of the mailbox noted as lost. Invented addresses only.

use mailcraft_model::sync::{EwsMailRequest, EwsScope};
use mailcraft_model::{FolderKind, Id, ServerFolder};
use serde_json::json;

use crate::Session;

const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// A session with an Exchange server account whose Inbox and a folder "Projects" are the
/// server's; the folder on screen is Projects.
fn session() -> (Session, Id, Id) {
    let mut s = Session::empty();
    let account =
        s.run("account.add", &json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": URL}})).unwrap()["id"].as_u64().unwrap();
    let mb = &mut s.mailbox;
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mb.folder_mut(inbox).unwrap().server = Some(ServerFolder { id: "INBOX-ID".into(), ..Default::default() });
    let projects = mb.add_folder(account, None, "Projects").unwrap();
    mb.folder_mut(projects).unwrap().server = Some(ServerFolder { id: "PROJECTS-ID".into(), ..Default::default() });
    s.view.folder = projects;
    (s, account, projects)
}

fn ask(s: &mut Session, params: serde_json::Value) -> EwsMailRequest {
    serde_json::from_value(s.run("sync.ewsRequest", &params).unwrap()).unwrap()
}

#[test]
fn a_light_look_reads_the_inbox_and_the_folder_on_screen() {
    let (mut s, account, _) = session();
    let light = ask(&mut s, json!({"account": account, "light": true, "background": true}));
    assert_eq!(light.scope, EwsScope::Light { also: vec!["PROJECTS-ID".to_owned()] });
    assert!(light.background && !light.list_folders && light.directory.is_none(), "no folder list, no calendar: {light:?}");
    let mut states: Vec<&str> = light.states.iter().map(|state| state.folder.as_str()).collect();
    states.sort_unstable();
    assert_eq!(states, ["INBOX-ID", "PROJECTS-ID"]);
}

#[test]
fn a_run_of_every_folder_names_the_folder_on_screen_to_read_after_the_inbox() {
    let (mut s, account, _) = session();
    let whole = ask(&mut s, json!({"account": account}));
    assert_eq!((whole.scope, whole.on_screen.as_str()), (EwsScope::All, "PROJECTS-ID"));
    // The Inbox on screen is read first anyway: nothing more is named.
    s.view.folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    assert!(ask(&mut s, json!({"account": account})).on_screen.is_empty());
    // A folder of another account (or none) names nothing either.
    s.view.folder = 0;
    assert!(ask(&mut s, json!({"account": account})).on_screen.is_empty());
}

/// What a whole run of the mailbox noted as lost (a page left out, the folders it read to their
/// end) stays noted through a light look started meanwhile: only a whole run begins a read anew.
#[test]
fn a_light_look_keeps_what_a_whole_run_noted() {
    let (mut s, account, _) = session();
    let _ = ask(&mut s, json!({"account": account}));
    s.ews_run_cut.insert(account);
    s.ews_run_read.entry(account).or_default().insert("INBOX-ID".into());
    let _ = ask(&mut s, json!({"account": account, "light": true, "background": true}));
    assert!(s.ews_run_cut.contains(&account), "a light look doesn't clear the cut");
    assert!(s.ews_run_read.get(&account).is_some_and(|read| read.contains("INBOX-ID")));
    // A whole run begins anew.
    let _ = ask(&mut s, json!({"account": account}));
    assert!(!s.ews_run_cut.contains(&account) && !s.ews_run_read.contains_key(&account));
}

/// An online archive is only ever read in part: its run begins its own read, as before (#1818).
#[test]
fn an_online_archives_run_still_begins_its_own_read() {
    let (mut s, account, _) = session();
    let archive = s.mailbox.add_archive(account).unwrap();
    s.ews_run_cut.insert(archive);
    let request = ask(&mut s, json!({"account": archive, "background": true}));
    assert!(request.archive && request.on_screen.is_empty());
    assert!(!s.ews_run_cut.contains(&archive));
}
