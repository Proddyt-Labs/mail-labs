// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folders moved and deleted for good while the server refuses, answers late or lists them again
//! (#3304, #3343, #3362), for the accounts whose folder changes go up: an Exchange server account,
//! its online archive and a Microsoft account. Results are made by hand; every name and id is
//! invented. (The tree itself: `mailcraft-model`'s `folder_tree_tests`. Against the stand-in:
//! `apps/mailcraft/src/ews_up_flow.rs`.)

use mailcraft_model::sync::{
    ArchiveSeen, ChangeOutcome, EwsFolderDeltas, EwsMailResult, FolderChange, FolderChangeDone, FolderListing, GraphFolder, GraphMailResult, Shown,
};
use mailcraft_model::{FolderKind, Id, Queued};
use serde_json::{Value, json};

use super::ews_mail::{apply_ews_mail, ews_mail_request};
use super::graph_mail::{apply_graph_mail, graph_mail_request};
use crate::Session;

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Exchange,
    Archive,
    Microsoft,
}

const KINDS: [Kind; 3] = [Kind::Exchange, Kind::Archive, Kind::Microsoft];

/// An account of a kind, and its server's folders as the server has them: (id, the folder it lies
/// in, name). An id is its folder's name.
struct Desk {
    s: Session,
    kind: Kind,
    account: Id,
    there: Vec<(String, String)>,
}

fn listed(id: &str, parent: &str) -> GraphFolder {
    let kind = if id == "Deleted Items" { FolderKind::Deleted } else { FolderKind::Custom };
    GraphFolder { id: id.into(), parent: parent.into(), name: id.into(), kind, ..Default::default() }
}

impl Desk {
    /// Deleted Items and the folders `there`, listed.
    fn new(kind: Kind, there: &[(&str, &str)]) -> Desk {
        let mut s = Session::empty();
        let added = match kind {
            Kind::Microsoft => s.run("account.add", &json!({"email": ME, "kind": "microsoft"})),
            _ => s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})),
        };
        let mut account = added.unwrap()["id"].as_u64().unwrap();
        if kind == Kind::Archive {
            let seen = EwsMailResult { account, email: ME.into(), url: URL.into(), archive: Some(ArchiveSeen::Present), ..Default::default() };
            apply_ews_mail(&mut s, seen).unwrap();
            account = s.mailbox.archive_of(account).unwrap().id;
        }
        let there = std::iter::once(&("Deleted Items", "")).chain(there).map(|(id, parent)| ((*id).into(), (*parent).into())).collect();
        let mut desk = Desk { s, kind, account, there };
        let all: Vec<String> = desk.there.iter().map(|(id, _)| id.clone()).collect();
        desk.run(Vec::new(), &all.iter().map(String::as_str).collect::<Vec<_>>());
        desk
    }

    /// A run that brings what became of `changes`, and the folder list: the whole of it for a
    /// Microsoft account; for the others `named` alone, as changed.
    fn run(&mut self, changes: Vec<FolderChangeDone>, named: &[&str]) -> Value {
        let account = self.account;
        let mut list: Vec<GraphFolder> = self.there.iter().map(|(id, parent)| listed(id, parent)).collect();
        if self.kind == Kind::Microsoft {
            let listing = Some(FolderListing { folders: list, complete: true });
            return apply_graph_mail(&mut self.s, GraphMailResult { account, email: ME.into(), changes, listing, ..Default::default() }).unwrap();
        }
        list.retain(|f| named.contains(&f.id.as_str()));
        let first = self.s.mailbox.folders.iter().all(|f| f.account != account || f.server.is_none());
        let folders = Some(EwsFolderDeltas { changed: list, afresh: first, ..Default::default() });
        let hierarchy = "H".into();
        apply_ews_mail(&mut self.s, EwsMailResult { account, email: ME.into(), url: URL.into(), changes, folders, hierarchy, ..Default::default() })
            .unwrap()
    }

    /// A run that ended after the server answered `changes`, before the folder list.
    fn cut(&mut self, changes: Vec<FolderChangeDone>) -> Value {
        let (account, email) = (self.account, ME.to_owned());
        match self.kind {
            Kind::Microsoft => apply_graph_mail(&mut self.s, GraphMailResult { account, email, changes, stopped: true, ..Default::default() }),
            _ => apply_ews_mail(&mut self.s, EwsMailResult { account, email, url: URL.into(), changes, stopped: true, ..Default::default() }),
        }
        .unwrap()
    }

    /// What the next run would ask for.
    fn asks(&self) -> Vec<FolderChange> {
        match self.kind {
            Kind::Microsoft => graph_mail_request(&self.s, self.account).unwrap().changes,
            _ => ews_mail_request(&self.s, self.account, false).unwrap().changes,
        }
    }

    fn deletions(&self) -> Vec<String> {
        let id = |c: FolderChange| if let FolderChange::Delete { id, .. } = c { Some(id) } else { None };
        self.asks().into_iter().filter_map(id).collect()
    }

    /// What each deletion calls its folder, should the server keep it.
    fn names(&self) -> Vec<(String, String)> {
        let of = |c: FolderChange| if let FolderChange::Delete { id, shown } = c { Some((id, shown.name)) } else { None };
        self.asks().into_iter().filter_map(of).collect()
    }

    fn moves(&self) -> Vec<(String, String)> {
        let of = |c: FolderChange| if let FolderChange::Move { id, parent, .. } = c { Some((id, parent)) } else { None };
        self.asks().into_iter().filter_map(of).collect()
    }

    fn id(&self, server: &str) -> Id {
        self.find(server).unwrap_or_else(|| panic!("{server} isn't here ({:?})", self.kind))
    }

    fn find(&self, server: &str) -> Option<Id> {
        self.s.mailbox.folder_by_server(self.account, server)
    }

    fn path(&self, server: &str) -> String {
        self.s.mailbox.folder_path(self.id(server))
    }

    fn move_to(&mut self, server: &str, to: Option<&str>) {
        let (id, to) = (self.id(server), to.map(|t| self.id(t)));
        self.s.run("folder.move", &json!({"id": id, "parent": to})).unwrap();
    }

    /// Deleted for good: a folder in Deleted Items already.
    fn delete(&mut self, server: &str) {
        let id = self.id(server);
        assert_eq!(self.s.run("folder.delete", &json!({"id": id})).unwrap()["permanently"], true);
    }
}

fn refused(change: &FolderChange) -> FolderChangeDone {
    FolderChangeDone { change: change.clone(), outcome: ChangeOutcome::Refused { why: "a folder of that name is there".into() } }
}

/// Clients in Projects, with Old beside it and Invoices in it; Clients moved to the top here, and
/// Projects then into Clients.
fn crossed(kind: Kind) -> Desk {
    let mut desk = Desk::new(kind, &[("Projects", ""), ("Clients", "Projects"), ("Old", "Projects"), ("Invoices", "Clients")]);
    desk.move_to("Clients", None);
    desk.move_to("Projects", Some("Clients"));
    desk
}

/// Everything lies as the server has it, and nothing is asked of it.
fn as_the_server_has_them(desk: &Desk, what: &str) {
    let paths: Vec<String> = ["Projects", "Clients", "Old", "Invoices"].iter().map(|f| desk.path(f)).collect();
    assert_eq!(paths, ["Projects", "Projects/Clients", "Projects/Old", "Projects/Clients/Invoices"], "{:?}, {what}", desk.kind);
    assert_eq!(desk.asks(), [], "{:?}, {what}", desk.kind);
}

#[test]
fn a_refused_move_whose_old_parent_was_moved_into_it_leaves_no_loop() {
    for kind in KINDS {
        let mut desk = crossed(kind);
        let asks = desk.asks();
        let [first, second] = asks.as_slice() else { panic!("{asks:?}") };
        assert!(matches!(first, FolderChange::Move { id, .. } if id == "Clients"), "{first:?}");
        // The run ended before the second move was answered.
        let said = desk.cut(vec![refused(first)]);
        as_the_server_has_them(&desk, "one answer");
        let lines = said["errors"].to_string();
        assert!(lines.contains("Clients") && lines.contains("Couldn't move the folder \\\"Projects\\\" on the server"), "{kind:?}: {lines}");
        // Both answered, in either order: each is said once.
        for order in [[first, second], [second, first]] {
            let mut desk = crossed(kind);
            let said = desk.cut(order.iter().map(|c| refused(c)).collect());
            as_the_server_has_them(&desk, "two answers");
            assert_eq!(said["errors"].as_array().unwrap().len(), 2, "{kind:?}: {said}");
        }
    }
}

#[test]
fn a_move_made_while_the_first_is_asked_leaves_no_loop() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Projects", ""), ("Clients", "Projects"), ("Old", "Projects"), ("Invoices", "Clients")]);
        desk.move_to("Clients", None);
        let asks = desk.asks();
        desk.move_to("Projects", Some("Clients"));
        desk.run(asks.iter().map(refused).collect(), &[]);
        as_the_server_has_them(&desk, "a move made meanwhile");
    }
}

#[test]
fn an_undo_after_the_server_moved_the_old_parent_leaves_no_loop() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Projects", ""), ("Clients", "Projects")]);
        desk.move_to("Clients", None);
        let asks = desk.asks();
        // The server takes it, and another program then moves Projects into Clients.
        desk.there = vec![("Deleted Items".into(), String::new()), ("Clients".into(), String::new()), ("Projects".into(), "Clients".into())];
        let done = asks.iter().map(|c| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::Done { folder: listed("Clients", "") } });
        desk.run(done.collect(), &["Clients", "Projects"]);
        assert_eq!(desk.path("Projects"), "Clients/Projects", "{kind:?}");
        desk.s.run("edit.undo", &json!({})).unwrap();
        assert_eq!((desk.path("Clients"), desk.path("Projects")), ("Clients".into(), "Clients/Projects".into()), "{kind:?}");
        assert_eq!(desk.asks(), [], "{kind:?}");
    }
}

#[test]
fn a_folder_moved_into_one_deleted_for_good_is_deleted_on_the_server_too() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Old", "Deleted Items"), ("Clients", ""), ("2025", "Clients")]);
        desk.move_to("Clients", Some("Old"));
        desk.delete("Old");
        let mut asked = desk.deletions();
        asked.sort();
        assert_eq!((asked, desk.moves()), (vec!["Clients".to_owned(), "Old".to_owned()], vec![]), "{kind:?}");
        assert!(desk.names().iter().all(|(id, name)| id == name), "{kind:?}: {:?}", desk.names());
    }
}

/// Clients, with 2025 in it, deleted for good from Deleted Items.
fn deleted(kind: Kind) -> Desk {
    let mut desk = Desk::new(kind, &[("Clients", "Deleted Items"), ("2025", "Clients"), ("Work", "")]);
    desk.delete("Clients");
    desk
}

#[test]
fn a_folder_whose_deletion_waits_is_not_brought_back_by_a_listing() {
    for kind in KINDS {
        let mut desk = deleted(kind);
        for _ in 0..2 {
            desk.run(Vec::new(), &["Clients", "2025"]);
            assert_eq!((desk.find("Clients"), desk.find("2025")), (None, None), "{kind:?}");
            assert_eq!(desk.deletions(), ["Clients"], "{kind:?}");
        }
    }
}

#[test]
fn a_new_folder_of_the_same_name_isnt_taken_for_the_one_being_deleted() {
    for kind in KINDS {
        let mut desk = deleted(kind);
        let bin = desk.id("Deleted Items");
        let made = desk.s.mailbox.add_folder(desk.account, Some(bin), "Clients").unwrap();
        desk.run(Vec::new(), &["Clients"]);
        assert!(desk.s.mailbox.folder(made).unwrap().server.is_none(), "{kind:?}");
        assert_eq!(desk.deletions(), ["Clients"], "{kind:?}");
    }
}

#[test]
fn a_folder_the_server_keeps_comes_back_and_that_is_said() {
    for kind in KINDS {
        let mut desk = deleted(kind);
        let asks = desk.asks();
        let kept = asks.iter().map(|c| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::NotShown { items: 1 } }).collect();
        let said = desk.run(kept, &["Clients", "2025"]);
        assert_eq!((desk.path("Clients"), desk.path("2025")), ("Deleted Items/Clients".into(), "Deleted Items/Clients/2025".into()), "{kind:?}");
        assert!(said["errors"].to_string().contains("wasn't deleted"), "{kind:?}: {said}");
        assert_eq!(desk.asks(), [], "{kind:?}");
    }
}

/// The run lists the folders before the move out is answered: the move still waits, or the folder
/// would be shown at the top while the server has it in the one that goes.
#[test]
fn a_folder_moved_out_of_one_being_deleted_keeps_its_move() {
    for kind in KINDS {
        // (Straight in it, and in a folder under it.)
        for from in ["Clients", "2025"] {
            let mut desk = Desk::new(kind, &[("Clients", "Deleted Items"), ("2025", "Clients"), ("Kept", from)]);
            desk.move_to("Kept", None);
            desk.delete("Clients");
            for named in [&["Clients", "2025", "Kept"][..], &[]] {
                desk.run(Vec::new(), named);
                assert_eq!(desk.path("Kept"), "Kept", "{kind:?}");
                assert_eq!(desk.moves(), [("Kept".to_owned(), String::new())], "{kind:?}, {from}");
            }
        }
    }
}

/// The folder it was in was deleted for good while its move was asked: refused, no move waits any
/// more, whether the run went on to the folder list or not.
#[test]
fn a_refused_move_out_of_a_folder_deleted_meanwhile_is_not_asked_again() {
    for kind in KINDS {
        for listed in [true, false] {
            let mut desk = Desk::new(kind, &[("Clients", "Deleted Items"), ("Kept", "Clients"), ("Work", "")]);
            desk.move_to("Kept", Some("Work"));
            let answers = desk.asks().iter().map(refused).collect();
            desk.delete("Clients");
            if listed {
                desk.run(answers, &["Clients", "Kept"])
            } else {
                desk.cut(answers)
            };
            assert_eq!((desk.path("Kept"), desk.moves()), ("Kept".into(), vec![]), "{kind:?}, {listed}");
            assert_eq!(desk.deletions(), ["Clients"], "{kind:?}, {listed}");
            // The server keeps Clients, for Kept is still in it: both are back where it has them.
            let kept = desk.asks().iter().map(|c| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::NotShown { items: 1 } }).collect();
            desk.run(kept, &["Clients", "Kept"]);
            assert_eq!((desk.path("Kept"), desk.asks()), ("Deleted Items/Clients/Kept".into(), vec![]), "{kind:?}, {listed}");
        }
    }
}

/// Kept's move to Work is on its way when it is moved back and Clients, with it, deleted for good:
/// the server then has Kept in Work, where deleting Clients doesn't reach it.
#[test]
fn a_folder_deleted_for_good_while_its_move_is_on_its_way_is_deleted_where_it_went() {
    for kind in KINDS {
        for taken in [true, false] {
            let mut desk = Desk::new(kind, &[("Clients", "Deleted Items"), ("Kept", "Clients"), ("Work", "")]);
            desk.move_to("Kept", Some("Work"));
            let asks = desk.asks();
            desk.move_to("Kept", Some("Clients"));
            desk.delete("Clients");
            assert_eq!(desk.deletions(), ["Clients"], "{kind:?}");
            if !taken {
                // (Refused, it is still in Clients, and goes with it.)
                desk.run(asks.iter().map(refused).collect(), &[]);
                assert_eq!((desk.find("Kept"), desk.deletions()), (None, vec!["Clients".to_owned()]), "{kind:?}");
                continue;
            }
            desk.there.iter_mut().filter(|(id, _)| id == "Kept").for_each(|(_, parent)| *parent = "Work".into());
            // (An Exchange server's answer to a move has no name.)
            let moved = || GraphFolder { name: String::new(), ..listed("Kept", "Work") };
            let done = |c: &FolderChange| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::Done { folder: moved() } };
            // (An answer taken in twice asks for nothing twice.)
            for _ in 0..2 {
                desk.run(asks.iter().map(done).collect(), &["Kept"]);
                assert_eq!(desk.find("Kept"), None, "{kind:?}");
                assert_eq!(desk.deletions(), ["Clients", "Kept"], "{kind:?}");
            }
            // What the owner had of it goes with the question, so that mail new there keeps it.
            let shown = |c: FolderChange| if let FolderChange::Delete { shown, .. } = c { Some(shown) } else { None };
            assert!(desk.asks().into_iter().filter_map(shown).all(|s| s.folders.contains(&Shown::key("Kept"))), "{kind:?}");
            // Kept there for that, it is the one said to be.
            let kept = |c: &FolderChange| match c {
                FolderChange::Delete { id, .. } if id == "Kept" => {
                    Some(FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::NotShown { items: 1 } })
                }
                _ => None,
            };
            let said = desk.cut(desk.asks().iter().filter_map(kept).collect())["errors"].to_string();
            assert!(said.contains("Kept") && !said.contains("Clients"), "{kind:?}: {said}");
        }
    }
}

/// The folder deleted for good is asked for itself, before the one its server last had it in: a move
/// on its way may have taken it out of that one, and the answer to it be lost.
#[test]
fn a_folder_deleted_for_good_is_deleted_there_though_the_answer_to_its_move_is_lost() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Projects", ""), ("Kept", "Projects")]);
        desk.move_to("Kept", Some("Deleted Items"));
        desk.move_to("Projects", Some("Kept"));
        desk.delete("Kept");
        let both = [("Kept", "Kept"), ("Projects", "Projects")].map(|(id, name)| (id.to_owned(), name.to_owned()));
        assert_eq!(desk.names(), both, "{kind:?}");
        desk.there.iter_mut().filter(|(id, _)| id == "Kept").for_each(|(_, parent)| *parent = "Deleted Items".into());
        desk.run(Vec::new(), &["Kept"]);
        assert_eq!((desk.find("Kept"), desk.names()), (None, both.to_vec()), "{kind:?}");
    }
}

/// Where it went is deleted for good as well: that deletion takes it along.
#[test]
fn a_folder_whose_move_ended_in_one_being_deleted_is_not_asked_for_on_its_own() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Old", "Deleted Items"), ("Clients", "Old"), ("Work", "Old"), ("Kept", "Clients")]);
        desk.move_to("Kept", Some("Work"));
        let asks = desk.asks();
        desk.move_to("Kept", Some("Clients"));
        desk.delete("Old");
        let done = |c: &FolderChange| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::Done { folder: listed("Kept", "Work") } };
        desk.cut(asks.iter().map(done).collect());
        assert_eq!(desk.deletions(), ["Old"], "{kind:?}");
    }
}

#[test]
fn a_folder_another_program_put_in_one_being_deleted_is_not_moved_out_there() {
    for kind in KINDS {
        let mut desk = deleted(kind);
        desk.there = vec![
            ("Deleted Items".into(), String::new()),
            ("Clients".into(), "Deleted Items".into()),
            ("2025".into(), "Clients".into()),
            ("Work".into(), "Clients".into()),
        ];
        desk.run(Vec::new(), &["Work"]);
        assert_eq!((desk.path("Work"), desk.moves()), ("Work".into(), vec![]), "{kind:?}");
        // The server keeps Clients, as it holds a folder the owner hadn't seen there: Work is in it.
        let kept = desk.asks().iter().map(|c| FolderChangeDone { change: c.clone(), outcome: ChangeOutcome::NotShown { items: 1 } }).collect();
        desk.run(kept, &["Clients", "2025", "Work"]);
        assert_eq!((desk.path("Work"), desk.asks()), ("Deleted Items/Clients/Work".into(), vec![]), "{kind:?}");
    }
}

#[test]
fn a_deletion_of_a_folder_that_is_here_is_not_sent() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Clients", "")]);
        desk.s.mailbox.queued.push(Queued::DeleteFolder { account: desk.account, id: "Clients".into(), shown: Default::default() });
        assert_eq!(desk.asks(), [], "{kind:?}");
    }
}

/// An account from before #3343 may have a folder on its server that is hidden here: its folder
/// list is read afresh, once.
#[test]
fn an_exchange_account_from_before_reads_its_folder_list_afresh_once() {
    let mut desk = Desk::new(Kind::Exchange, &[("Clients", "")]);
    assert_eq!(ews_mail_request(&desk.s, desk.account, false).unwrap().hierarchy, "H");
    let mut saved = serde_json::to_value(&desk.s.mailbox).unwrap();
    let ews = saved["accounts"].as_array_mut().unwrap().iter_mut().find_map(|a| a.get_mut("ews")).unwrap();
    ews.as_object_mut().unwrap().remove("wholeDeletes");
    desk.s.mailbox = serde_json::from_value(saved).unwrap();
    assert_eq!(ews_mail_request(&desk.s, desk.account, false).unwrap().hierarchy, "");
    let list = EwsFolderDeltas {
        changed: vec![listed("Deleted Items", ""), listed("Clients", ""), listed("Hidden", "")],
        afresh: true,
        ..Default::default()
    };
    let result =
        EwsMailResult { account: desk.account, email: ME.into(), url: URL.into(), folders: Some(list), hierarchy: "H2".into(), ..Default::default() };
    apply_ews_mail(&mut desk.s, result).unwrap();
    assert!(desk.find("Hidden").is_some());
    assert_eq!(ews_mail_request(&desk.s, desk.account, false).unwrap().hierarchy, "H2");
}

/// A read past folders that couldn't be read may have left the hidden one out (#3343): the list
/// goes on from there, so that what is deleted on the server still goes here, and is read whole
/// again a day later, until one read has every folder.
#[test]
fn a_folder_list_read_past_folders_it_couldnt_read_is_read_afresh_again_later() {
    for (unreadable_in, unreadable_anywhere) in [(vec![String::new()], false), (Vec::new(), true)] {
        let mut desk = Desk::new(Kind::Exchange, &[("Clients", "")]);
        desk.s.mailbox.account_mut(desk.account).unwrap().ews.as_mut().unwrap().whole_deletes = false;
        let list = |more: &[&str]| EwsFolderDeltas {
            changed: ["Deleted Items", "Clients"].iter().chain(more).map(|f| listed(f, "")).collect(),
            afresh: true,
            ..Default::default()
        };
        let take = |desk: &mut Desk, folders: EwsFolderDeltas| {
            let result = EwsMailResult {
                account: desk.account,
                email: ME.into(),
                url: URL.into(),
                folders: Some(folders),
                hierarchy: "H2".into(),
                ..Default::default()
            };
            apply_ews_mail(&mut desk.s, result).unwrap();
        };
        let from = |desk: &Desk| ews_mail_request(&desk.s, desk.account, false).unwrap().hierarchy;
        let start = desk.s.now();
        desk.s.clock.now = Some(start);
        assert_eq!(from(&desk), "");
        take(&mut desk, EwsFolderDeltas { unreadable_in: unreadable_in.clone(), unreadable_anywhere, ..list(&[]) });
        assert_eq!(from(&desk), "H2", "not in every run");
        // (Kept in the file, as the state the list goes on from is.)
        desk.s.mailbox = serde_json::from_value(serde_json::to_value(&desk.s.mailbox).unwrap()).unwrap();
        take(&mut desk, EwsFolderDeltas::default());
        assert_eq!(from(&desk), "H2", "a list that goes on proves nothing, and puts nothing off");
        desk.s.clock.now = Some(start + mailcraft_time::DAY);
        assert_eq!(from(&desk), "", "a day later");
        take(&mut desk, list(&["Hidden"]));
        assert!(desk.find("Hidden").is_some());
        desk.s.clock.now = Some(start + 3 * mailcraft_time::DAY);
        assert_eq!(from(&desk), "H2", "read whole: done");
    }
}

/// The same for one that went with the folder: its move out was asked, and it lies here since in a
/// folder the server doesn't have, in the one deleted. What lies deepest there is asked for first.
#[test]
fn a_folder_whose_move_waits_is_asked_for_itself_when_the_one_it_is_in_is_deleted() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Projects", "Deleted Items"), ("Kept", "Projects"), ("Work", "")]);
        desk.move_to("Kept", Some("Work"));
        let projects = desk.id("Projects");
        let new = desk.s.mailbox.add_folder(desk.account, Some(projects), "New").unwrap();
        let kept = desk.id("Kept");
        desk.s.run("folder.move", &json!({"id": kept, "parent": new})).unwrap();
        desk.delete("Projects");
        assert_eq!(desk.deletions(), ["Kept", "Projects"], "{kind:?}");
    }
}

/// Another program moved Kept out of Clients while the deletion of Clients waits: Kept comes back.
/// Clients is still to go, after the mailbox is opened again too, and no longer with Kept, should
/// that be moved back into it: the owner sees it now.
#[test]
fn a_folder_moved_out_of_one_being_deleted_comes_back_and_the_deletion_waits_on() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Clients", "Deleted Items"), ("Kept", "Clients"), ("Work", "")]);
        desk.delete("Clients");
        desk.there.iter_mut().filter(|(id, _)| id == "Kept").for_each(|(_, parent)| *parent = "Work".into());
        desk.run(Vec::new(), &["Kept"]);
        let from = |desk: &Desk| (kind != Kind::Microsoft).then(|| ews_mail_request(&desk.s, desk.account, false).unwrap().hierarchy);
        // (What lies in Kept there may not be named by a list that goes on: it is read afresh, once.)
        assert!(from(&desk).is_none_or(|h| h.is_empty()), "{kind:?}");
        // (An online archive's folders aren't kept in the file.)
        if kind != Kind::Archive {
            desk.s.mailbox = serde_json::from_value(serde_json::to_value(&desk.s.mailbox).unwrap()).unwrap();
            desk.s.mailbox.repair();
        }
        assert_eq!((desk.path("Kept"), desk.find("Clients")), ("Work/Kept".into(), None), "{kind:?}");
        let [FolderChange::Delete { id, shown }] = &desk.asks()[..] else { panic!("{kind:?}: {:?}", desk.asks()) };
        assert_eq!((id.as_str(), &shown.folders), ("Clients", &vec![Shown::key("Clients")]), "{kind:?}");
        desk.run(Vec::new(), &["Kept"]);
        assert!(from(&desk).is_none_or(|h| h == "H"), "{kind:?}");
    }
}

/// A run that stopped before it read the folder list afresh, as what it asked of the folders needs.
#[test]
fn a_folder_list_to_be_read_afresh_is_when_the_run_stopped_first() {
    let mut desk = Desk::new(Kind::Exchange, &[("Clients", "")]);
    let (account, email) = (desk.account, ME.to_owned());
    let result = EwsMailResult { account, email, url: URL.into(), reread_folders: true, stopped: true, ..Default::default() };
    let before = desk.s.rev();
    apply_ews_mail(&mut desk.s, result).unwrap();
    assert_ne!(desk.s.rev(), before, "it is saved, though nothing else came of the run");
    // (An Inbox pass between them lists no folders, and forgets nothing.)
    assert!(!ews_mail_request(&desk.s, account, true).unwrap().list_folders);
    desk.cut(Vec::new());
    assert_eq!(ews_mail_request(&desk.s, account, false).unwrap().hierarchy, "");
    desk.run(Vec::new(), &[]);
    assert_eq!(ews_mail_request(&desk.s, account, false).unwrap().hierarchy, "H", "once");
}

/// The server's no to a move or a rename is about the one it was asked for: a newer one, made
/// while the run was under way, stays and is asked for next (#3530). Refused in its turn, it is
/// put back to how the server has the folder.
#[test]
fn a_refused_change_leaves_a_newer_one_of_the_same_folder() {
    for kind in KINDS {
        let mut desk = Desk::new(kind, &[("Projects", ""), ("Clients", ""), ("Work", "")]);
        let id = desk.id("Work");
        let name = |desk: &mut Desk, name: &str| drop(desk.s.run("folder.rename", &json!({"id": id, "name": name})).unwrap());
        // Moved, and moved again.
        desk.move_to("Work", Some("Projects"));
        let asks = desk.asks();
        desk.move_to("Work", Some("Clients"));
        let said = desk.run(asks.iter().map(refused).collect(), &[]);
        assert!(said["errors"].to_string().contains("Couldn't move the folder \\\"Work\\\""), "{kind:?}: {said}");
        assert_eq!((desk.path("Work"), desk.moves()), ("Clients/Work".into(), vec![("Work".into(), "Clients".into())]), "{kind:?}");
        let asks = desk.asks();
        desk.run(asks.iter().map(refused).collect(), &[]);
        assert_eq!((desk.path("Work"), desk.asks().len()), ("Work".into(), 0), "{kind:?}");
        // Renamed, and renamed again.
        name(&mut desk, "First");
        let asks = desk.asks();
        name(&mut desk, "Second");
        let said = desk.run(asks.iter().map(refused).collect(), &[]);
        assert!(said["errors"].to_string().contains("Couldn't rename the folder \\\"First\\\""), "{kind:?}: {said}");
        let asks = desk.asks();
        assert!(matches!(asks.as_slice(), [FolderChange::Rename { name, .. }] if name == "Second"), "{kind:?}: {asks:?}");
        desk.run(asks.iter().map(refused).collect(), &[]);
        assert_eq!((desk.path("Work"), desk.asks().len()), ("Work".into(), 0), "{kind:?}");
        // Moved, and then renamed: the move is put back, the name isn't.
        desk.move_to("Work", Some("Projects"));
        let asks = desk.asks();
        name(&mut desk, "Third");
        desk.run(asks.iter().map(refused).collect(), &[]);
        assert_eq!((desk.path("Work"), desk.asks().len()), ("Third".into(), 1), "{kind:?}");
    }
}
