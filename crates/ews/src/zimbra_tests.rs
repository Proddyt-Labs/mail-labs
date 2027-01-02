// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Zimbra's EWS, against the strict stand-in behaving as it does: its `SyncFolderItems` leaves an
//! item's `ItemId` out unless it is asked for the ids alone, so a folder's changes were a page that
//! can't be taken in and nothing of the mailbox came down. The listing steps down to the ids, and
//! what a list shows of each message is asked with `GetItem`.

use std::sync::atomic::AtomicBool;

use mailcraft_model::FlagStatus;
use mailcraft_model::sync::{ChangeOutcome, EwsFolderState, EwsMailRequest, EwsMailResult, FolderChange, GraphFolder, Shown};

use crate::standin::{AUTHORIZATION, Hostile, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

fn request() -> EwsMailRequest {
    EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), list_folders: true, ..Default::default() }
}

fn pieces(standin: &StandIn, request: &EwsMailRequest) -> Vec<EwsMailResult> {
    let cancel = AtomicBool::new(false);
    let mut pieces = Vec::new();
    block_on(sync_mail(&client(), standin, request, &cancel, &mut |_| true, &mut |piece| pieces.push(piece))).unwrap();
    pieces
}

fn whole(pieces: Vec<EwsMailResult>) -> EwsMailResult {
    let mut all = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| all.absorb(piece));
    all
}

fn run(standin: &StandIn) -> EwsMailResult {
    whole(pieces(standin, &request()))
}

/// The run that goes on from where `first` left each folder.
fn from(first: &[EwsMailResult]) -> EwsMailRequest {
    let hierarchy = first.iter().find_map(|p| (!p.hierarchy.is_empty()).then(|| p.hierarchy.clone())).unwrap_or_default();
    let mut states: Vec<EwsFolderState> = Vec::new();
    for page in first.iter().flat_map(|p| &p.pages) {
        states.retain(|s| s.folder != page.folder);
        states.push(EwsFolderState { folder: page.folder.clone(), state: page.state.clone() });
    }
    EwsMailRequest { hierarchy, states, ..request() }
}

#[test]
fn mail_from_a_server_that_leaves_the_ids_out_of_its_changes_comes_down_whole() {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        s.zimbra_ids = true;
        let id = s.deliver("inbox", "Kickoff", false);
        s.deliver("inbox", "Budget", true);
        let item = s.items.iter_mut().find(|i| i.id == id).unwrap();
        item.cc = vec![("Kit".into(), "kit@example.org".into())];
        item.categories = vec!["Blue".into()];
    }
    let result = run(&standin);
    assert!(result.whole, "{:?}", result.errors);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert_eq!(messages.iter().map(|m| m.subject.as_str()).collect::<Vec<_>>(), ["Kickoff", "Budget"]);
    let kickoff = messages[0];
    assert!(!kickoff.server.id.is_empty() && !kickoff.cut);
    assert_eq!(kickoff.from.email, "zoe@example.org");
    assert_eq!(kickoff.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), ["ada@example.org"]);
    assert_eq!(kickoff.cc.iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), ["kit@example.org"]);
    assert_eq!(kickoff.server.categories, ["Blue"]);
    assert!(messages[1].server.read == Some(true) && kickoff.received != 0);
    let state = standin.state();
    // Once stepped down, every listing asks for the ids alone, and GetItem for the rest.
    let syncs: Vec<_> = state.requests.iter().filter(|r| r.operation == "SyncFolderItems").collect();
    assert!(syncs.iter().skip(1).all(|r| r.body.contains(">IdOnly<") && !r.body.contains("AdditionalProperties")), "the ids alone after the first");
    assert!(state.requests.iter().any(|r| r.operation == "GetItem" && r.body.contains("item:Subject") && r.code == "NoError"));
}

#[test]
fn a_message_gone_since_it_was_listed_is_left_out_and_the_page_taken_in() {
    let standin = StandIn::new();
    let gone = {
        let mut s = standin.state();
        s.zimbra_ids = true;
        s.deliver("inbox", "Kept", false);
        let gone = s.deliver("inbox", "Gone", false);
        s.gone_from_get_item = vec![gone.clone()];
        gone
    };
    let result = run(&standin);
    assert!(result.whole, "{:?}", result.errors);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert_eq!(messages.iter().map(|m| m.subject.as_str()).collect::<Vec<_>>(), ["Kept"]);
    assert!(messages.iter().all(|m| m.server.id != gone));
}

/// A message kept as its id alone would read as one with nothing set, over what is kept of it
/// (its read state, flag, categories): a page the server won't say what a list shows of is not
/// taken in, and is read again.
#[test]
fn a_page_whose_messages_getitem_refuses_is_held_back() {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        s.zimbra_ids = true;
        s.deliver("inbox", "Kickoff", true);
        s.refuses_get_item = true;
    }
    let result = run(&standin);
    assert!(!result.whole);
    assert!(result.pages.iter().all(|p| p.messages.is_empty()), "nothing of the page is taken in");
    standin.state().refuses_get_item = false;
    let again = run(&standin);
    assert!(again.whole, "{:?}", again.errors);
    let messages: Vec<_> = again.pages.iter().flat_map(|p| &p.messages).collect();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].server.read == Some(true) && messages[0].subject == "Kickoff");
}

/// A folder the ids alone don't make readable either (here, items whose ids are too long to
/// keep) is blocked, and the folders after it are listed in the shape they were: not item by
/// item, which would leave the preview and the flag out.
#[test]
fn a_folder_the_ids_alone_dont_make_readable_leaves_the_others_as_they_were() {
    let standin = StandIn::new();
    let bad = {
        let mut s = standin.state();
        let bad = s.add_folder("Box");
        s.deliver(&bad, "In the box", false);
        // A folder read after the blocked one: its message comes with its preview and flag.
        let after = s.add_folder("After");
        let id = s.deliver(&after, "Agenda", false);
        let item = s.items.iter_mut().find(|i| i.id == id).unwrap();
        (item.preview, item.flagged, item.flag) = ("Items to go over".into(), true, "Flagged".into());
        s.deliver("inbox", "Kickoff", false);
        s.hostile = Some(Hostile::BadItems);
        s.bad_items_in = bad.clone();
        bad
    };
    let result = run(&standin);
    assert_eq!(result.blocked, vec![bad]);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert!(messages.iter().any(|m| m.subject == "Kickoff"));
    let agenda = messages.iter().find(|m| m.subject == "Agenda").unwrap();
    assert_eq!((agenda.preview.as_str(), agenda.server.flag), ("Items to go over", FlagStatus::Flagged));
    let state = standin.state();
    assert!(!state.requests.iter().any(|r| r.operation == "GetItem" && r.body.contains("item:IsDraft")), "no folder was listed item by item");
}

/// An item changed twice since the folder was last read is named twice in one page: it is asked
/// for once, and both changes take what was found of it (the second didn't find it, and held the
/// folder back on every run).
#[test]
fn an_item_changed_twice_since_the_last_read_is_asked_once_and_taken_in() {
    let standin = StandIn::new();
    let id = {
        let mut s = standin.state();
        s.zimbra_ids = true;
        s.deliver("inbox", "Plan", false)
    };
    let first = pieces(&standin, &request());
    {
        let mut s = standin.state();
        s.edit_subject(&id, "Plan, again");
        s.edit_subject(&id, "Plan, at last");
        s.requests.clear();
    }
    let again = whole(pieces(&standin, &from(&first)));
    assert!(again.whole, "{:?}", again.errors);
    let changed: Vec<_> = again.pages.iter().flat_map(|p| &p.messages).collect();
    assert!(!changed.is_empty() && changed.iter().all(|m| m.server.id == id && m.subject == "Plan, at last"));
    let state = standin.state();
    let listed: Vec<_> = state.requests.iter().filter(|r| r.operation == "GetItem" && r.body.contains("item:IsDraft")).collect();
    assert!(listed.iter().all(|r| r.body.matches("<t:ItemId ").count() == 1), "asked once");
}

/// The same from a server whose listing gives no recipients (Exchange 2010's, which `GetItem`
/// is asked for them): every copy of an item named twice in one page takes them, not the last
/// copy alone, and none is left marked as cut.
#[test]
fn an_item_named_twice_has_its_recipients_on_every_copy() {
    let standin = StandIn::new();
    let id = {
        let mut s = standin.state();
        s.exchange2010 = true;
        s.deliver("inbox", "Plan", false)
    };
    let first = pieces(&standin, &request());
    {
        let mut s = standin.state();
        s.edit_subject(&id, "Plan, again");
        s.edit_subject(&id, "Plan, at last");
    }
    let again = whole(pieces(&standin, &from(&first)));
    assert!(again.whole, "{:?}", again.errors);
    let changed: Vec<_> = again.pages.iter().flat_map(|p| &p.messages).filter(|m| m.server.id == id).collect();
    assert!(changed.len() > 1, "the page names the item twice");
    assert!(changed.iter().all(|m| m.to.iter().any(|a| a.email == "ada@example.org") && !m.cut));
}

#[test]
fn the_list_fields_are_asked_without_the_body_and_read_by_the_id_asked() {
    let op = GetItemListed::new(&["A1".to_owned(), "\u{1}bad".to_owned(), "A2".to_owned()]);
    let request = op.element().write();
    assert!(request.contains(">IdOnly<") && request.contains("item:Subject") && request.contains("message:From"));
    assert!(
        !request.contains("item:Preview") && !request.contains("item:Flag") && !request.contains("item:Body"),
        "only Exchange 2010's schema, no body"
    );
    assert!(request.contains("item:IsDraft"), "a draft is listed as one");
    assert_eq!(request.matches("<t:ItemId ").count(), 2, "an id with a control character in it isn't asked");
    let newer = GetItemListed::new(&["A1".to_owned()]).with_preview(true).element().write();
    assert!(newer.contains("item:Preview") && newer.contains("item:Flag"), "a server that knows them is asked them");
}

/// A server that knows the preview and the flag (Exchange 2013 and later) but leaves the ids out
/// of its changes: what a list shows of each message comes with them.
#[test]
fn the_preview_and_the_flag_come_with_each_message_of_a_server_that_knows_them() {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        s.zimbra_ids = true;
        let id = s.deliver("inbox", "Agenda", false);
        let item = s.items.iter_mut().find(|i| i.id == id).unwrap();
        (item.preview, item.flagged, item.flag) = ("Items to go over".into(), true, "Flagged".into());
    }
    let result = run(&standin);
    assert!(result.whole, "{:?}", result.errors);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    let agenda = messages.iter().find(|m| m.subject == "Agenda").unwrap();
    assert_eq!((agenda.preview.as_str(), agenda.server.flag), ("Items to go over", FlagStatus::Flagged));
}

/// A server that said it lacks the preview and the flag (the run listing in [`Shape::Lean`]) and
/// leaves the ids out: what a list shows is asked without them, so that `GetItem`, which refuses
/// them too, doesn't block the folder.
#[test]
fn a_server_that_lacks_the_preview_isnt_asked_it_once_the_listing_steps_down_to_the_ids() {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        s.zimbra_ids = true;
        s.lacks_preview = true;
        s.deliver("inbox", "Kickoff", false);
    }
    let result = run(&standin);
    assert!(result.whole, "{:?}", result.errors);
    assert!(result.blocked.is_empty());
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert!(messages.iter().any(|m| m.subject == "Kickoff"));
}

/// A folder blocked by an item the server refuses puts the listing back in the shape it was: the
/// folder after it is asked as before (`Default` and the other properties), not by the ids alone.
#[test]
fn a_folder_blocked_by_a_refused_item_leaves_the_others_in_the_shape_they_were() {
    let standin = StandIn::new();
    let after = {
        let mut s = standin.state();
        s.zimbra_ids = true;
        let refused = s.add_folder("Refused");
        let id = s.deliver(&refused, "Refused", false);
        s.refused_in_get_item.push(id);
        let after = s.add_folder("After");
        s.deliver(&after, "Agenda", false);
        after
    };
    let result = run(&standin);
    assert_eq!(result.blocked.len(), 1);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert!(messages.iter().any(|m| m.subject == "Agenda"));
    let state = standin.state();
    let first = state.requests.iter().find(|r| r.operation == "SyncFolderItems" && r.body.contains(&after)).unwrap();
    assert!(first.body.contains(">Default<"), "the folder after the blocked one is first asked as before");
}

/// A message with no recipients (a draft, or one sent by Bcc alone), listed by the ids alone: what
/// `GetItem` gave of it is taken as it is, and it isn't asked again for its recipients.
#[test]
fn a_message_with_no_recipients_listed_by_the_ids_isnt_asked_again() {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        s.zimbra_ids = true;
        let id = s.deliver("inbox", "Note to self", true);
        let item = s.items.iter_mut().find(|i| i.id == id).unwrap();
        (item.to, item.cc) = (Vec::new(), Vec::new());
    }
    let result = run(&standin);
    assert!(result.whole, "{:?}", result.errors);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    let note = messages.iter().find(|m| m.subject == "Note to self").unwrap();
    assert!(note.to.is_empty() && note.cc.is_empty() && !note.cut);
    let state = standin.state();
    assert_eq!(
        state.requests.iter().filter(|r| r.operation == "GetItem" && r.body.contains("message:ToRecipients")).count(),
        1,
        "the recipients asked once, with what a list shows"
    );
}

/// An item the server always refuses (`GetItem` answers it with an error of its own) blocks its
/// folder, as a page that can't be taken in: more such folders than the run stops after in a row
/// are each blocked, and the folder after them is read.
#[test]
fn an_item_the_server_always_refuses_blocks_its_folder_and_the_others_go_on() {
    let standin = StandIn::new();
    let refused: Vec<String> = {
        let mut s = standin.state();
        s.zimbra_ids = true;
        let mut refused = Vec::new();
        for name in ["One", "Two", "Three", "Four"] {
            let folder = s.add_folder(name);
            let id = s.deliver(&folder, "Refused", false);
            s.deliver(&folder, "Answered", false);
            s.refused_in_get_item.push(id);
            refused.push(folder);
        }
        let after = s.add_folder("After");
        s.deliver(&after, "Agenda", false);
        refused
    };
    let result = run(&standin);
    let mut blocked = result.blocked.clone();
    blocked.sort();
    let mut expected = refused.clone();
    expected.sort();
    assert_eq!(blocked, expected);
    let messages: Vec<_> = result.pages.iter().flat_map(|p| &p.messages).collect();
    assert!(messages.iter().any(|m| m.subject == "Agenda"), "the folder after them is read");
    assert!(messages.iter().all(|m| m.subject != "Answered" && m.subject != "Refused"), "a blocked folder's page is held back");
}

/// Before a folder is deleted for good, the server is asked for the ids of what it holds there
/// (AU3-H7) and for nothing more (#3189): asked for the recipients too, Exchange 2010 refuses the
/// page and Zimbra leaves the ids out of it, and the check ended there with the folder kept. In each
/// row the owner is shown what one run brought down, and then deletes the folder, in a run that
/// reads and in one that only goes up.
#[test]
fn a_folder_deleted_for_good_is_checked_by_the_ids_alone() {
    let page = usize::try_from(crate::run::PAGE).unwrap();
    let mut wrong = Vec::new();
    for (server, exchange2010, zimbra_ids) in
        [("a newer one", false, false), ("Exchange 2010", true, false), ("Zimbra", false, true), ("both", true, true)]
    {
        // How many messages of the folder under it were shown, and whether one arrived since, which
        // the server lists last: on a page of its own when those shown fill one.
        for (shown, since) in [(2, false), (2, true), (page, true), (page + 1, false)] {
            for push_only in [false, true] {
                let standin = StandIn::new();
                let (top, sub) = {
                    let mut s = standin.state();
                    (s.exchange2010, s.zimbra_ids) = (exchange2010, zimbra_ids);
                    let (top, sub) = (s.add_folder("Old projects"), s.add_folder("2025"));
                    s.folders.iter_mut().filter(|f| f.id == sub).for_each(|f| f.parent = top.clone());
                    s.deliver(&top, "Plan", true);
                    (0..shown).for_each(|n| drop(s.deliver(&sub, &format!("Plan {n}"), true)));
                    (top, sub)
                };
                let first = pieces(&standin, &request());
                let ids = first.iter().flat_map(|p| &p.pages).flat_map(|p| &p.messages).map(|m| m.server.id.as_str());
                let what = Shown::of("Old projects", [top.as_str(), sub.as_str()], ids);
                if since {
                    standin.state().deliver(&sub, "Arrived since", false);
                }
                standin.state().requests.clear();
                let changes = vec![FolderChange::Delete { id: top.clone(), shown: what }];
                let result = whole(pieces(&standin, &EwsMailRequest { changes, push_only, ..from(&first) }));

                let state = standin.state();
                // The check's requests for the folders' items: one for each page, for the ids alone.
                let asked = state.requests.iter().skip_while(|r| r.operation != "SyncFolderItems").take_while(|r| r.operation == "SyncFolderItems");
                let asked: Vec<bool> = asked.map(|r| r.code == "NoError" && r.body.contains(">IdOnly<") && !r.body.contains("FieldURI")).collect();
                let listed = result.folders.iter().flat_map(|f| &f.changed).any(|f| f.id == top);
                let arrived = result.pages.iter().flat_map(|p| &p.messages).filter(|m| m.subject == "Arrived since").count();
                let there = state.folders.iter().any(|f| f.id == top);
                let got = (&result.changes[0].outcome, state.deletes.len(), there, asked, listed, arrived, result.whole);
                // Kept, the folder comes back in a run that reads, and the message with it.
                let back = since && !push_only;
                let outcome = if since { ChangeOutcome::NotShown { items: 1 } } else { ChangeOutcome::Done { folder: GraphFolder::default() } };
                let pages = vec![true; if shown < page { 2 } else { 3 }];
                let want = (&outcome, usize::from(!since), since, pages, back, usize::from(back), !push_only);
                if got != want {
                    wrong.push(format!("{server}, {shown} shown, one since {since}, only up {push_only}: {got:?}, not {want:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Items that come without an id that can be used, asked for the ids alone, are no check: the folder
/// stays on the server (AU3-H7, #3189).
#[test]
fn a_folder_whose_items_have_no_usable_id_is_not_deleted() {
    for (server, exchange2010, zimbra_ids) in [("a newer one", false, false), ("Exchange 2010", true, false), ("Zimbra", false, true)] {
        let standin = StandIn::new();
        let folder = {
            let mut s = standin.state();
            (s.exchange2010, s.zimbra_ids) = (exchange2010, zimbra_ids);
            let folder = s.add_folder("Old projects");
            s.deliver(&folder, "Plan", true);
            folder
        };
        let first = pieces(&standin, &request());
        let ids = first.iter().flat_map(|p| &p.pages).flat_map(|p| &p.messages).map(|m| m.server.id.as_str());
        let shown = Shown::of("Old projects", [folder.as_str()], ids);
        standin.state().hostile = Some(Hostile::BadItems);
        let changes = vec![FolderChange::Delete { id: folder.clone(), shown }];
        let result = whole(pieces(&standin, &EwsMailRequest { changes, push_only: true, ..from(&first) }));
        let outcome = &result.changes[0].outcome;
        assert!(matches!(outcome, ChangeOutcome::Refused { why } if why.contains("couldn't be checked first")), "{server}: {outcome:?}");
        let state = standin.state();
        assert!(state.deletes.is_empty() && state.folders.iter().any(|f| f.id == folder), "{server}");
    }
}
